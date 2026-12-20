// Rust guideline compliant 2026-10-30
//! Registry of first-party plugin config-schema declarations.
//!
//! Declarations are centralized in this library (PRD 6.3): the host consults
//! the registry during activation without loading any plugin, and each plugin
//! artifact links this same crate for activation-side re-validation. Entries
//! are appended as plugin crates land (decision 20: the M1 framework ships
//! with the lookup in place and real schemas attach per crate). The 16c
//! config groups land as two plugin-slug entries: the jobs-local group rides
//! the `fr-shell` row and the goal, schedule, tool-goal, tool-jobs, and
//! tool-todo groups merge into the single `fr-tools-builtin` row (one plugin
//! = one config object; key order follows the dsh config-catalog package
//! order).

use std::sync::OnceLock;

use crate::schema::{Finite, Properties, Property, Schema};

/// Looks up the schema declared for `plugin`, or [`None`] when absent.
///
/// Assembly skips config validation for the rows without a declaration (the
/// dsh `absent` semantics): third-party artifacts have no host-side schema
/// and re-validate inside their own artifact instead.
#[must_use]
pub fn lookup(plugin: &str) -> Option<&'static Schema> {
    table()
        .iter()
        .find(|(name, _)| *name == plugin)
        .map(|(_, schema)| schema)
}

/// The table, built once at first lookup: the `Properties` construction is
/// fallible only against duplicate keys, which the compile-time-known table
/// cannot carry (a duplicate would be a programmer error; the panic text
/// names the violated invariant, never a data-dependent condition).
fn table() -> &'static [(&'static str, Schema)] {
    static TABLE: OnceLock<Vec<(&'static str, Schema)>> = OnceLock::new();
    TABLE.get_or_init(build_table)
}
/// The declarations for the 16c config groups (kebab-case keys, the dsh
/// schemastery constraints ported from the six dsh packages; the 16d
/// interaction keys join the flat builtin row).
#[expect(
    clippy::too_many_lines,
    reason = "the tuple table mirrors the dsh plugin configs one arm per group; splitting it would hide the correspondence"
)]
fn build_table() -> Vec<(&'static str, Schema)> {
    vec![
        (
            "fr-shell",
            object(vec![
                integer_property(
                    "max-concurrent-jobs-per-owner",
                    1,
                    Some(MAX_SAFE_INTEGER),
                    10,
                    "Maximum running plus stopping jobs per owner or in the shared bucket.",
                ),
                integer_property(
                    "retain-bytes",
                    1,
                    Some(MAX_SAFE_INTEGER),
                    262_144,
                    "Live ring retention per job in UTF-8 bytes.",
                ),
                integer_property(
                    "settled-retain-bytes",
                    1,
                    Some(MAX_SAFE_INTEGER),
                    16_384,
                    "Ring retention kept after a job settles, in UTF-8 bytes.",
                ),
                integer_property(
                    "pump-poll-ms",
                    1,
                    Some(MAX_SAFE_INTEGER),
                    150,
                    "Poll interval for a job's pull sources, in milliseconds.",
                ),
                string_property(
                    "backend-type",
                    &[],
                    "shell",
                    "Registry type the local PTY backend registers under.",
                ),
                string_property(
                    "shell-dialect",
                    &["bash", "pwsh"],
                    "bash",
                    "Interactive shell dialect; selects the argv, environment, and startup defaults.",
                ),
                optional_string_property(
                    "shell-path",
                    "Interactive shell executable; empty selects the dialect default.",
                ),
                optional_string_array_property(
                    "shell-args",
                    "Shell argument list; empty selects the dialect default.",
                ),
                boolean_default_property(
                    "terminal-backend",
                    false,
                    "Mount the local PTY backend family (the web profile's browser-terminal band; the dsh web bundle mounts the terminal controller while the base bundle mounts none).",
                ),
                string_property(
                    "execution-backend",
                    &["local", "ssh"],
                    "local",
                    "Process and terminal execution backend: local providers or the remote SSH helper provider face (PRD 19.2 entry 141).",
                ),
                number_property("rows", None, None, 40.0, "Terminal rows."),
                number_property("cols", None, None, 160.0, "Terminal columns."),
                number_property(
                    "scrollback-lines",
                    None,
                    None,
                    10_000.0,
                    "Maximum retained logical lines.",
                ),
                number_property(
                    "scrollback-max-bytes",
                    None,
                    None,
                    4_194_304.0,
                    "Maximum retained UTF-8 bytes.",
                ),
                number_property(
                    "max-read-bytes",
                    None,
                    None,
                    262_144.0,
                    "Maximum bytes returned by one read or settled viewport.",
                ),
                number_property(
                    "poll-interval-ms",
                    None,
                    None,
                    50.0,
                    "Readiness polling interval in milliseconds.",
                ),
                number_property(
                    "exact-probe-after-ms",
                    None,
                    None,
                    150.0,
                    "Delay before the exact syscall probes, in milliseconds.",
                ),
                number_property(
                    "idle-silence-ms",
                    None,
                    None,
                    3_000.0,
                    "Silence duration that settles a send as inferred idle, in milliseconds.",
                ),
                number_property(
                    "handoff-grace-ms",
                    None,
                    None,
                    500.0,
                    "Extra wait for the foreground handoff once a prompt marker was seen, in milliseconds.",
                ),
                number_property(
                    "prompt-tail-grace-ms",
                    None,
                    None,
                    0.0,
                    "Extra wait for the prompt tail; zero means no extension.",
                ),
                number_property(
                    "timeout-ms",
                    None,
                    None,
                    30_000.0,
                    "Absolute bound for one send and the complete pwsh startup, in milliseconds.",
                ),
                number_property(
                    "dispose-grace-ms",
                    None,
                    None,
                    3_000.0,
                    "Grace before teardown escalates to SIGKILL, in milliseconds.",
                ),
                group_property(
                    "bash-local",
                    "Foreground bash executor budgets (the dsh dsh-bash-local package config).",
                    vec![
                        optional_string_property(
                            "cwd",
                            "Default working directory for commands; omission uses the launch directory.",
                        ),
                        number_property(
                            "timeout-ms",
                            None,
                            None,
                            120_000.0,
                            "Default foreground timeout in milliseconds.",
                        ),
                        number_property(
                            "max-timeout-ms",
                            None,
                            None,
                            600_000.0,
                            "Upper bound for per-call timeout overrides, in milliseconds.",
                        ),
                        number_property(
                            "max-output-bytes",
                            None,
                            None,
                            64_000.0,
                            "Per-stream in-memory output cap; overflow spills to a temp file.",
                        ),
                    ],
                ),
            ]),
        ),
        (
            "fr-tools-builtin",
            object(vec![
                string_property(
                    "fs-backend",
                    &["local", "ssh"],
                    "local",
                    "Filesystem backend: the host-local fs domain or the remote SSH helper filesystem provider face (PRD 19.2 entry 141).",
                ),
                number_property(
                    "default-max-goal-rounds",
                    None,
                    None,
                    256.0,
                    "Total rounds used when a create request omits its own cap.",
                ),
                integer_property(
                    "delivery-history-days",
                    1,
                    Some(3_650),
                    30,
                    "Delivery-history window retained per task, in days.",
                ),
                integer_property(
                    "delivery-history-records",
                    1,
                    Some(10_000),
                    200,
                    "Retained delivery records per task; the older of the cap and the window wins.",
                ),
                integer_property(
                    "blocked-after-consecutive-rounds",
                    1,
                    None,
                    3,
                    "Minimum admitted goal rounds before the model may self-report blocked.",
                ),
                number_property(
                    "wait-timeout-ms",
                    Some(1.0),
                    None,
                    30_000.0,
                    "Wait duration applied when a wait omits its timeout_ms.",
                ),
                number_property(
                    "max-wait-timeout-ms",
                    Some(1.0),
                    None,
                    600_000.0,
                    "Hard cap on any single wait; a larger model-supplied timeout clamps down to it.",
                ),
                string_property(
                    "completion-delivery",
                    &["quiet", "wakeup"],
                    "wakeup",
                    "How an uncollected completion reaches an idle owner: wakeup opens a turn, quiet leaves it pending.",
                ),
                optional_number_property(
                    "max-consecutive-wakes",
                    "Turns one owner may have opened by completion wakes before notices degrade to injection.",
                ),
                boolean_property(
                    "allow-parallel-in-progress",
                    "Whether several todos may be in_progress at once; false restores single-active discipline.",
                ),
                string_property(
                    "mode",
                    &["legacy", "timed"],
                    "legacy",
                    "Tool definition selected by this Cordis row. Defaults to the blocking legacy tool.",
                ),
                number_property(
                    "timeout",
                    None,
                    None,
                    120.0,
                    "Foreground wait before automatic continuation. Defaults to 120 seconds.",
                ),
                integer_property(
                    "max-search-results",
                    1,
                    None,
                    100,
                    "Maximum authorized hits returned by one session search call.",
                ),
                integer_property(
                    "search-timeout-ms",
                    1,
                    Some(2_147_483_647),
                    30_000,
                    "Cooperative full-text search deadline in milliseconds.",
                ),
                string_property(
                    "journal-mode",
                    &["wal", "delete", "truncate", "persist"],
                    "wal",
                    "SQLite journal mode for the derived search index.",
                ),
                integer_property(
                    "default-limit",
                    1,
                    Some(MAX_SAFE_INTEGER - 1),
                    20,
                    "Page size when a session search request omits limit.",
                ),
                integer_property(
                    "max-limit",
                    1,
                    Some(MAX_SAFE_INTEGER - 1),
                    100,
                    "Largest accepted session search page size.",
                ),
                integer_property(
                    "snippet-chars",
                    1,
                    None,
                    240,
                    "Maximum snippet length in Unicode code points.",
                ),
                integer_property(
                    "persisted-read-concurrency",
                    1,
                    Some(MAX_SAFE_INTEGER),
                    4,
                    "Maximum concurrent persisted-log reads in one inherited batch read.",
                ),
                integer_property(
                    "prepared-session-cache-size",
                    1,
                    Some(MAX_SAFE_INTEGER),
                    5,
                    "Maximum cold prepared observations the inherited reader retains for reuse.",
                ),
                boolean_default_property(
                    "enable-run-in-background",
                    true,
                    "Whether terminal sends accept the background variant that returns a job id.",
                ),
                boolean_default_property(
                    "promote-on-timeout",
                    true,
                    "Keep a foreground command that reaches its timeout running as a background job instead of killing it.",
                ),
                boolean_property(
                    "sample-over-cap-glob-results",
                    "Whether an over-cap glob page is sampled across top-level entries instead of taking the modification-time head.",
                ),
                integer_property(
                    "max-result-bytes",
                    64,
                    Some(MAX_SAFE_INTEGER),
                    262_144,
                    "Maximum UTF-8 bytes in one complete terminal or task-output result.",
                ),
                string_property(
                    "backend-type",
                    &[],
                    "shell",
                    "PTY backend used for each owner-isolated persistent shell (the merged persistent family; the pwsh twin carries the same key).",
                ),
                number_property(
                    "timeout-ms",
                    None,
                    None,
                    300_000.0,
                    "Wall-clock limit for one persistent-shell command, in milliseconds.",
                ),
                number_property(
                    "max-output-chars",
                    None,
                    None,
                    16_000.0,
                    "Maximum persistent-shell command-output characters before clipping.",
                ),
                string_property(
                    "description",
                    &[],
                    "Run commands in a persistent bash shell. State, including the current directory and exported environment variables, persists across calls for this agent.",
                    "Model-facing persistent-shell tool description (the bash twin's text; the pwsh twin defaults to its PowerShell wording).",
                ),
                group_property(
                    "web",
                    "Execution-time provider pins for the web seam; each read applies to the next search or fetch.",
                    vec![
                        optional_string_property(
                            "search-provider",
                            "Explicit search provider id; omitted = auto-select when exactly one usable.",
                        ),
                        optional_string_property(
                            "fetch-provider",
                            "Explicit fetch provider id; omitted = auto-select when exactly one usable.",
                        ),
                    ],
                ),
                group_property(
                    "tool-web",
                    "Which web tools to register, search bounds, per-tool budgets, and the fetch output cap.",
                    vec![
                        boolean_default_property("search", true, "Register `web_search`."),
                        boolean_default_property("fetch", true, "Register `web_fetch`."),
                        number_property(
                            "search-max-results",
                            None,
                            None,
                            8.0,
                            "Upper bound on sources returned by one `web_search` call.",
                        ),
                        number_property(
                            "search-max-queries",
                            None,
                            None,
                            4.0,
                            "Upper bound on queries accepted by one `web_search` call.",
                        ),
                        number_property(
                            "fetch-timeout-ms",
                            None,
                            None,
                            30_000.0,
                            "Cooperative timeout budget (ms) for `web_fetch`.",
                        ),
                        number_property(
                            "search-timeout-ms",
                            None,
                            None,
                            30_000.0,
                            "Cooperative timeout budget (ms) for `web_search`.",
                        ),
                        number_property(
                            "fetch-max-output-chars",
                            None,
                            None,
                            200_000.0,
                            "Cap on source characters converted and complete `web_fetch` output characters.",
                        ),
                    ],
                ),
                group_property(
                    "web-deepseek-api",
                    "The DeepSeek Search and Fetch API providers' shared credential and request settings.",
                    vec![
                        optional_string_property(
                            "api-key",
                            "Literal DeepSeek API key; prefer `api-key-env` so no secret enters configuration files.",
                        ),
                        string_property(
                            "api-key-env",
                            &[],
                            "DEEPSEEK_API_KEY",
                            "Credential reference resolved for each operation.",
                        ),
                        string_property(
                            "base-url",
                            &[],
                            "https://api.deepseek.com/v1/tools",
                            "API base including its path prefix; `/search` and `/fetch` are appended.",
                        ),
                        integer_property(
                            "count",
                            1,
                            Some(50),
                            10,
                            "Search API results per search, from 1 through 50; a smaller request bound wins.",
                        ),
                        boolean_default_property(
                            "send-original-question",
                            true,
                            "Send the triggering user question, bounded to 128 characters, as `ori_question`.",
                        ),
                    ],
                ),
                group_property(
                    "web-fetch-http",
                    "The local HTTP fetch provider's transport and size limits plus its user agent.",
                    vec![
                        number_property(
                            "max-response-bytes",
                            None,
                            None,
                            5_000_000.0,
                            "Maximum response body size in bytes.",
                        ),
                        number_property(
                            "max-body-chars",
                            None,
                            None,
                            100_000.0,
                            "Maximum decoded body length in characters.",
                        ),
                        number_property(
                            "timeout-ms",
                            None,
                            None,
                            30_000.0,
                            "Default fetch timeout in milliseconds.",
                        ),
                        number_property(
                            "max-redirects",
                            None,
                            None,
                            5.0,
                            "Maximum number of same-origin redirect hops to follow.",
                        ),
                        string_property(
                            "user-agent",
                            &[],
                            "fly-rafter/0.1.0 (+https://github.com/greatwallisme/fly-rafter)",
                            "User-Agent header sent on every request; the live default rides the product attribution's version.",
                        ),
                    ],
                ),
                group_property(
                    "web-search-deepseek",
                    "The DeepSeek Anthropic-format search provider's credential, endpoint, and request bounds.",
                    vec![
                        optional_string_property(
                            "api-key",
                            "Literal DeepSeek API key; prefer `api-key-env` so no secret enters configuration files.",
                        ),
                        string_property(
                            "api-key-env",
                            &[],
                            "DEEPSEEK_API_KEY",
                            "Credential reference resolved for each search.",
                        ),
                        optional_string_property(
                            "base-url",
                            "Anthropic-compatible endpoint base; `/messages` is appended.",
                        ),
                        string_property(
                            "model",
                            &[],
                            "deepseek-v4-flash",
                            "Anthropic-format model name.",
                        ),
                        string_property(
                            "api-version",
                            &[],
                            "2023-06-01",
                            "`anthropic-version` header value.",
                        ),
                        integer_property(
                            "max-tokens",
                            1,
                            None,
                            4_096,
                            "Upper bound on generated tokens for the Messages request.",
                        ),
                        integer_property(
                            "max-uses",
                            1,
                            None,
                            5,
                            "Maximum `web_search` server-tool uses per request.",
                        ),
                    ],
                ),
                group_property(
                    "web-search-exa",
                    "The Exa search provider's credential and request defaults.",
                    vec![
                        optional_string_property(
                            "api-key",
                            "Exa API key; falls back to the `EXA_API_KEY` environment variable; empty leaves the provider unavailable.",
                        ),
                        optional_string_property(
                            "base-url",
                            "Endpoint base; `/search` is appended.",
                        ),
                        optional_enum_property(
                            "search-type",
                            &["auto", "keyword", "neural"],
                            "Retrieval mode sent as Exa's `type`.",
                        ),
                        optional_integer_property(
                            "num-results",
                            1,
                            "Default result count when a request carries no `maxResults`.",
                        ),
                        optional_integer_property(
                            "highlights-per-result",
                            1,
                            "Highlight sentences requested per result.",
                        ),
                    ],
                ),
                group_property(
                    "web-search-perplexity",
                    "The Perplexity search provider's credential and request defaults.",
                    vec![
                        optional_string_property(
                            "api-key",
                            "Perplexity API key; falls back to the `PERPLEXITY_API_KEY` environment variable; empty leaves the provider unavailable.",
                        ),
                        optional_string_property(
                            "base-url",
                            "Endpoint base; `/chat/completions` is appended.",
                        ),
                        optional_string_property("model", "Search model name."),
                        optional_integer_property(
                            "max-tokens",
                            1,
                            "Upper bound on generated answer tokens.",
                        ),
                        optional_enum_property(
                            "search-recency",
                            &["day", "week", "month", "year"],
                            "Recency window sent as `search_recency_filter`.",
                        ),
                    ],
                ),
                group_property(
                    "skill",
                    "The skill registry's completed-catalog cache capacity.",
                    vec![integer_property(
                        "collect-cache-max-entries",
                        1,
                        Some(MAX_SAFE_INTEGER),
                        128,
                        "Maximum number of completed cwd/provider catalogs kept in memory.",
                    )],
                ),
                group_property(
                    "skill-filesystem",
                    "The local filesystem skill provider's roots, watch behavior, and bundled root.",
                    vec![
                        string_property(
                            "provider-name",
                            &[],
                            "filesystem",
                            "Unique provider name.",
                        ),
                        boolean_default_property(
                            "include-default-roots",
                            true,
                            "Whether project and user roots are included around custom roots.",
                        ),
                        optional_string_property(
                            "fr-home",
                            "Harness config root; defaults to `$FR_HOME` or `~/.fly-rafter`.",
                        ),
                        optional_string_property(
                            "agents-home",
                            "Shared agent config root; defaults to `$FR_AGENTS_HOME` or `~/.agents`.",
                        ),
                        optional_string_array_property(
                            "custom-skill-dirs",
                            "Additional skill roots scanned after project roots and before user roots; empty selects none.",
                        ),
                        boolean_default_property(
                            "watch",
                            true,
                            "Whether host-local skill roots are watched for catalog changes.",
                        ),
                        boolean_default_property(
                            "watch-use-polling",
                            false,
                            "Whether the watcher uses polling instead of native filesystem events.",
                        ),
                        integer_property(
                            "watch-stability-threshold-ms",
                            1,
                            Some(MAX_SAFE_INTEGER),
                            200,
                            "Milliseconds a changed skill entry must remain stable before it is observed.",
                        ),
                        integer_property(
                            "watch-poll-interval-ms",
                            1,
                            Some(MAX_SAFE_INTEGER),
                            100,
                            "Milliseconds between stability or polling probes.",
                        ),
                        integer_property(
                            "watch-max-projects",
                            1,
                            Some(MAX_SAFE_INTEGER),
                            128,
                            "Maximum distinct project roots whose skill directories remain watched.",
                        ),
                        boolean_default_property(
                            "watch-follow-symlinks",
                            true,
                            "Whether watched symbolic links follow their target files.",
                        ),
                        optional_string_property(
                            "bundled-skill-dir",
                            "Bundled skill root; defaults to `$FR_BUNDLED_SKILL_DIR` when default roots are included, otherwise mounts none.",
                        ),
                    ],
                ),
                group_property(
                    "tool-skill",
                    "The model-facing skill catalog's description budget.",
                    vec![integer_property(
                        "catalog-description-max-length",
                        3,
                        Some(MAX_SAFE_INTEGER),
                        500,
                        "Maximum normalized description length rendered in the session catalog; minimum 3.",
                    )],
                ),
            ]),
        ),
        ("fr-compaction", compaction_row()),
        ("fr-llm-deepseek", llm_deepseek_row()),
        ("fr-llm-openai", llm_provider_row("fr-llm-openai")),
        ("fr-llm-anthropic", llm_provider_row("fr-llm-anthropic")),
        ("fr-llm-retry", llm_retry_row()),
        ("fr-working-directory", working_directory_row()),
        ("fr-time-context", time_context_row()),
        ("fr-agent-default-model", agent_default_model_row()),
        ("fr-subagent", subagent_row()),
        ("fr-subagent-acp", subagent_acp_row()),
        ("fr-ptc", ptc_row()),
        ("fr-session-projection-cache", projection_cache_row()),
        ("fr-session-title", session_title_row()),
        (
            "fr-session-title-first-prompt-llm",
            session_title_first_prompt_row(),
        ),
        ("fr-agent-loop", agent_loop_row()),
        ("fr-system-prompt", system_prompt_row()),
        ("fr-tools", tools_row()),
        ("fr-attachment", attachment_row()),
        ("fr-approval", approval_row()),
        ("fr-permission-presets", permission_presets_row()),
        ("fr-sandbox", sandbox_row()),
        ("fr-session", session_row()),
        ("fr-guard-repeat-reminder", repeat_reminder_row()),
        ("fr-storage", storage_row()),
        ("fr-credentials-local", credentials_local_row()),
        ("fr-lsp-stdio", lsp_stdio_row()),
        ("fr-tool-lsp", tool_lsp_row()),
        ("fr-hooks-claude-code", hooks_claude_code_row()),
        ("fr-hooks-codex", hooks_codex_row()),
        ("fr-webhook", webhook_row()),
        ("fr-webhook-github", webhook_github_row()),
        ("fr-worktree", worktree_row()),
        ("fr-workflow-ptc", workflow_ptc_row()),
        ("fr-tool-workflow", tool_workflow_row()),
        ("fr-ssh", ssh_row()),
        ("fr-fs-ssh", object(vec![])),
        ("fr-subprocess-ssh", object(vec![])),
        ("fr-sandbox-ssh", object(vec![])),
        ("fr-acp", acp_row()),
        ("fr-sdk", sdk_row()),
        ("fr-tui", tui_row()),
        ("fr-web", web_row()),
        ("fr-web-connection", web_connection_row()),
        ("fr-web-gateway", web_gateway_row()),
        ("fr-feedback", feedback_row()),
        ("fr-changes", changes_row()),
        ("fr-agent-preset", agent_preset_row()),
    ]
}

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
fn agent_preset_row() -> Schema {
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

/// The `fr-feedback` declaration (appendix v3 §8.5; the dsh
/// `message-feedback` `Config.maxNoteBytes` required-value twin in
/// kebab-case): the one note byte cap, required with no default — the
/// bundle row supplies it (the dsh Config validation face).
fn feedback_row() -> Schema {
    object(vec![required_integer_property(
        "max-note-bytes",
        1,
        "Maximum UTF-8 byte length accepted for one message-feedback note.",
    )])
}

/// The `fr-changes` declaration (appendix v3 §8.5 W5 row; the dsh
/// `workspace-changes` `Config` twin in kebab-case): the five bounds,
/// every one a positive integer with its dsh default (`z.number()
/// .default(...)`) — the plugin applies them when a deployment omits
/// them, exactly like the dsh schema face.
fn changes_row() -> Schema {
    object(vec![
        integer_property(
            "timeout-ms",
            1,
            None,
            30_000,
            "Milliseconds one git command may run before the turn's record is abandoned.",
        ),
        integer_property(
            "output-max-bytes",
            1,
            None,
            8 * 1024 * 1024,
            "Bytes of git output retained per command; a larger diff listing abandons the record.",
        ),
        integer_property(
            "max-files",
            1,
            None,
            500,
            "Maximum files carried by one summary; the total still reports the complete count.",
        ),
        integer_property(
            "max-file-bytes",
            1,
            None,
            2 * 1024 * 1024,
            "Bytes a file may hold to be captured around a file-tool edit or read from a snapshot for its comparison.",
        ),
        integer_property(
            "diff-timeout-ms",
            1,
            None,
            100,
            "Milliseconds a line comparison may run before it degrades to whole-file replacement.",
        ),
    ])
}

/// The `fr-web` declaration (appendix v3 §3/§9.2): the listener keys plus the
/// runtime keys. `host` and `port` are required (the web profile bundle
/// supplies defaults `127.0.0.1`/`3080`); an omitted `tls` serves plain HTTP,
/// and an explicit `tls` carries both material paths.
fn web_row() -> Schema {
    let tls = Schema::Object {
        properties: Properties::try_from(vec![
            required_string_property(
                "cert-file",
                "Certificate chain file, leaf certificate first, PEM.",
            ),
            required_string_property(
                "key-file",
                "Private key file for the chain's leaf certificate, unencrypted PEM.",
            ),
        ])
        .expect("the tls group carries unique keys"),
        additional_properties: false,
        description: Some("TLS material; an explicit pair serves HTTPS.".to_owned()),
    };
    object(vec![
        required_string_property(
            "host",
            "Listen address: one concrete IPv4 or IPv6 literal of a local interface (a domain name and a wildcard address are refused).",
        ),
        Property {
            name: "port".to_owned(),
            required: true,
            schema: Schema::Integer {
                min: Some(0),
                max: Some(65_535),
                default: None,
                description: Some("Listen port; zero requests an OS-assigned port.".to_owned()),
            },
        },
        Property {
            name: "tls".to_owned(),
            required: false,
            schema: tls,
        },
        string_property(
            "compression",
            &["none", "gzip"],
            "none",
            "Response compression for socket-backed HTTP responses.",
        ),
        integer_property(
            "compression-level",
            0,
            Some(9),
            1,
            "Gzip DEFLATE level from 0 through 9.",
        ),
        integer_property(
            "compression-threshold-bytes",
            0,
            Some(MAX_SAFE_INTEGER),
            1024,
            "Minimum known response length eligible for gzip; unknown-length streams are eligible.",
        ),
        boolean_default_property(
            "open-browser",
            true,
            "Open a browser at the listening URL on startup.",
        ),
        boolean_default_property(
            "print-url",
            true,
            "Print the URL line after the composition settles.",
        ),
        optional_string_property(
            "public-url",
            "Advertised root URL; absent uses the listener's origin.",
        ),
        boolean_default_property(
            "surface-context",
            true,
            "Contribute the runtime surface context.",
        ),
    ])
}

/// The `fr-web-connection` declaration (appendix v3 §9.2): the trust fence's
/// `trusted-hosts`, the cookie lifetime, the `/api` body cap, and the recovery
/// timing injected into the served page.
fn web_gateway_row() -> Schema {
    object(vec![
        integer_property(
            "websocket-heartbeat-interval-ms",
            1,
            Some(MAX_SAFE_INTEGER),
            2_000,
            "Interval between WebSocket Ping control frames in milliseconds.",
        ),
        integer_property(
            "stream-inbox-bytes",
            1,
            Some(MAX_SAFE_INTEGER),
            262_144,
            "Buffered uplink frame bytes one logical stream may hold before it fails with gateway/uplink-overflow.",
        ),
    ])
}

fn web_connection_row() -> Schema {
    let recovery = Schema::Object {
        properties: Properties::try_from(vec![
            integer_property(
                "backoff-base-ms",
                0,
                Some(MAX_SAFE_INTEGER),
                500,
                "Initial reconnect backoff in milliseconds.",
            ),
            integer_property(
                "backoff-factor",
                1,
                Some(100),
                2,
                "Exponential backoff factor between reconnect attempts.",
            ),
            integer_property(
                "backoff-max-ms",
                0,
                Some(MAX_SAFE_INTEGER),
                10_000,
                "Ceiling for the reconnect backoff in milliseconds.",
            ),
            integer_property(
                "generation-ready-warn-ms",
                0,
                Some(MAX_SAFE_INTEGER),
                3_000,
                "Delay before warning that a new client generation is not ready (it never cancels).",
            ),
            integer_property(
                "generation-ready-timeout-ms",
                0,
                Some(MAX_SAFE_INTEGER),
                15_000,
                "Deadline for a new client generation to become ready before aborting.",
            ),
        ])
        .expect("the recovery group carries unique keys"),
        additional_properties: false,
        description: Some("Browser reconnect timing injected into the served page.".to_owned()),
    };
    object(vec![
        optional_string_array_property(
            "trusted-hosts",
            "Non-loopback authorities this deployment serves (exact host:port, or port-less host on any port); loopback and the bind literal are always accepted.",
        ),
        integer_property(
            "cookie-max-age-days",
            1,
            Some(MAX_SAFE_INTEGER),
            30,
            "Absolute browser and API cookie lifetime in days.",
        ),
        integer_property(
            "max-request-body-bytes",
            1,
            Some(MAX_SAFE_INTEGER),
            314_572_800,
            "Maximum buffered JSON body for every /api request (300 MiB default).",
        ),
        Property {
            name: "recovery".to_owned(),
            required: false,
            schema: recovery,
        },
    ])
}

/// The `fr-working-directory` declaration (dsh
/// `session/working-directory` Config 1:1): the one optional
/// deployment fallback directory (dsh `defaultDirectory`, kebab-case;
/// the dsh constructor validates absolute at runtime). The activation
/// row reaches `setup` since ABI v7; the plugin currently reads only
/// the omitted-value default (`process.cwd()`), so this rail documents
/// the surface and rejects foreign keys at assembly until the row
/// reader lands (see `doc/review/storage-working-directory.md` P1 #11).
fn working_directory_row() -> Schema {
    object(vec![optional_string_property(
        "default-directory",
        "Absolute execution-world fallback directory; omitted values use the launch directory.",
    )])
}

/// The `fr-time-context` declaration (the dsh `dsh-time-context` Config
/// 1:1, `packages/context/time-context/src/index.ts`): the fallback display
/// zone and the durable-injection interval. Both keys are optional; the
/// defaults live in the row so a composed row without a config still
/// resolves to the dsh behaviour (process zone, ten minutes).
///
/// `refresh-interval-ms` is declared as a number with a `0` floor: dsh
/// accepts any non-negative safe integer, and `0` is the documented
/// "inject at every eligible step" value. The safe-integer ceiling is
/// enforced by the activation (the dsh `Number.isSafeInteger` check),
/// not by the rail, because the rail's number domain is f64.
fn time_context_row() -> Schema {
    object(vec![
        optional_string_property(
            "time-zone",
            "Fallback display zone when the open turn has no unique browser zone; omitted uses the process zone.",
        ),
        number_property(
            "refresh-interval-ms",
            Some(0.0),
            None,
            600_000.0,
            "Minimum milliseconds between durable injections in one session; 0 injects at every eligible step.",
        ),
    ])
}

/// The `fr-agent-default-model` declaration (dsh
/// `packages/core/agent-default-model` Config 1:1): the default
/// `provider` / `model` / `reasoning-effort` every Agent entry point reads
/// at creation time. The dsh base bundle pins `deepseek-official` /
/// `deepseek-flash` explicitly; fr declares the same pair as the rail
/// defaults so a row composed without a config still resolves.
fn agent_default_model_row() -> Schema {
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
fn subagent_row() -> Schema {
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
            "Expose the advisory list_subagent_models tool over the live LLM catalog; absent keeps it disabled.",
        ),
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
            "Maximum live children sharing uninterrupted continuable parent links.",
        ),
    ])
}

/// The `fr-subagent-acp` declaration (dsh `subagent-acp` Config 1:1,
/// kebab-case keys): the provider name, the child executable and its
/// arguments, the permission policy, the explicit child environment, and
/// the two dispose graces. The graces stay plain numbers in the rail (dsh
/// `z.number()`); the activation-time constructor enforces the positive
/// finite bound against the shared timer ceiling.
fn subagent_acp_row() -> Schema {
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
fn acp_row() -> Schema {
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

/// The `fr-sdk` row (the dsh sdk-jsonrpc-server `JsonRpcConfig` 1:1): the
/// one deployment key reporting max-token termination as an accepted
/// result. The schema default stays false (the dsh
/// `Schema.boolean().default(false)` twin); the shipped sdk bundle maps
/// the environment variable the Q1A way (PRD decision 48).
fn sdk_row() -> Schema {
    object(vec![boolean_default_property(
        "max-tokens-as-success",
        false,
        "Report max-token turn/subagent termination as a successful SDK result.",
    )])
}

/// The `fr-tui` row (the dsh `TuiConfig.showReasoning` twin at the pinned
/// tui commit): the one reasoning-display deployment key. The schema
/// default stays true (the dsh `z.boolean().default(true)` twin); the
/// plugin applies the same fallback when the key is absent from the
/// activation config (PRD 18.2 reasoning display, decision 52).
fn tui_row() -> Schema {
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

/// The `fr-ptc` row: the PTC runtime deployment table (the dsh
/// `NodeConfig` defaults at config.ts lines 31-44; the integer budgets
/// are safe-integer numbers in the loader's own accounting).
fn ptc_row() -> Schema {
    object(vec![
        string_property(
            "execution-mode",
            &["per-call", "persistent-in-memory"],
            "per-call",
            "One fresh process per call, or one retained REPL process per state owner.",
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
            "Combined serialized logs, completion and diagnostic byte cap.",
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
            Some(4_294_967_295),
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
            "grace-ms",
            1,
            Some(MAX_SAFE_INTEGER),
            3_000,
            "Managed process termination and output-drain grace in milliseconds.",
        ),
        group_property(
            "launch",
            "Worker invocation in the subprocess execution world; omission selects the local carrier (node-script with the node executable).",
            vec![
                required_enum_property(
                    "kind",
                    &["node-script", "embedded"],
                    "Start a Node executable with a JavaScript bootstrap, or a packaged executable embedding the private worker.",
                ),
                required_string_property(
                    "executable",
                    "Executable name or path resolved by the subprocess provider.",
                ),
                optional_string_property(
                    "bootstrap-path",
                    "Absolute preinstalled bootstrap for node-script; omission maps the package bootstrap into the execution world.",
                ),
            ],
        ),
    ])
}

/// The `fr-llm-retry` declaration: the executor owns no config (dsh
/// `z.object({})`; providers carry `retryPolicy` under their own rows) —
/// an empty closed object rejects any key at assembly time (the dsh
/// schema layer gate; the plugin's `validateConfig` copy keeps the dsh
/// wording for the config-relay slice).
fn llm_retry_row() -> Schema {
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

/// Reads one declared string property's default for `plugin` (the model
/// selection rail's defaults face): `None` for an unknown plugin, an
/// undeclared key, or a property without a declared default.
#[must_use]
pub fn string_default(plugin: &str, key: &str) -> Option<String> {
    let schema = lookup(plugin)?;
    let Schema::Object { properties, .. } = schema else {
        return None;
    };
    properties
        .iter()
        .find(|property| property.name == key)
        .and_then(|property| {
            let Schema::String { default, .. } = &property.schema else {
                return None;
            };
            default.clone()
        })
}

/// The `fr-llm-deepseek` declaration: the model-selection rail keys the
/// host reads when baking the entry facts (`provider`/`model`/`reasoning-effort`,
/// plus the adapter's endpoint key). The row's remaining deployment keys
/// stay open (`additional_properties`) until their own schema slice lands,
/// so existing rows keep validating; the rail itself is exactly the dsh
/// base `agent-default-model` row twin (provider/model defaults, dsh
/// base/cordis.patch.yml:88-94).
fn llm_deepseek_row() -> Schema {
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
fn provider_models_property() -> Property {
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

fn llm_provider_row(plugin: &str) -> Schema {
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

/// The `fr-compaction` declaration: the dsh compaction-basic schemastery
/// face (`packages/compaction/compaction-basic/src/index.ts:81-128`) with
/// kebab-case keys — the nine policy fields top-level, the exact-target
/// policy table, and the automatic-listener switch.
/// One required integer property with a lower bound and no schema
/// default (the dsh `required().min(1)` face).
fn required_integer_property(name: &str, min: i64, description: &str) -> Property {
    Property {
        name: name.to_owned(),
        required: true,
        schema: Schema::Integer {
            min: Some(min),
            max: None,
            default: None,
            description: Some(description.to_owned()),
        },
    }
}

/// The `fr-session-title` declaration (dsh session-title Config 1:1,
/// kebab-case keys): the three required deterministic-fallback and
/// accepted-title limits with no defaults (the bundle rows supply
/// 5/40/80). The cross-field `fallback-max-bytes` <= `max-title-bytes`
/// bound is the activation-time revalidation (the 002/22d judgment).
fn session_title_row() -> Schema {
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
fn session_title_first_prompt_row() -> Schema {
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
        optional_string_property(
            "provider",
            "Explicit provider route half; must be paired with `model`.",
        ),
        optional_string_property(
            "model",
            "Explicit model id half; must be paired with `provider`.",
        ),
    ])
}

/// The `fr-session-projection-cache` declaration: both write-behind
/// throttles are required deployment choices (the dsh `Config`), stated
/// explicitly by the composition (REQ-FR-SESSION-23).
fn projection_cache_row() -> Schema {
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
/// scheduler's per-step parallel cap plus the `agents` startup table (dsh
/// `Config.agents`, index.ts:345-357 1:1 — the 36e carrier) and the
/// launcher-owned identity map (dsh `CONFIGURED_AGENT_IDENTITIES_KEY`;
/// the host injects it post-compose, patch files never set it).
fn agent_loop_row() -> Schema {
    let agent_entry = Schema::Object {
        properties: Properties::try_from(vec![
            required_string_property(
                "id",
                "Stable config label used in logs and as the fresh combined-id prefix.",
            ),
            optional_string_property(
                "session-id",
                "Optional stable identity; remounts resume its materialized history, while first use creates it fresh.",
            ),
            optional_string_property("provider", "Provider route for created agents."),
            optional_string_property("model", "Model name for created agents."),
            optional_string_property(
                "reasoning-effort",
                "Adapter-owned reasoning effort for the selected provider/model route.",
            ),
            Property {
                name: "max-tokens".to_owned(),
                required: false,
                schema: Schema::Integer {
                    min: Some(1),
                    max: Some(MAX_SAFE_INTEGER),
                    default: None,
                    description: Some(
                        "Maximum output tokens for each conversation-model request.".to_owned(),
                    ),
                },
            },
            optional_string_property("cwd", "Optional workspace for a fresh session."),
            optional_string_property(
                "resume-session-id",
                "Persisted session to resume instead of creating a fresh session.",
            ),
        ])
        .expect("the agent entry declaration carries unique keys"),
        additional_properties: false,
        description: Some("Agents created or resumed at plugin startup.".to_owned()),
    };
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
            schema: Schema::Array {
                items: Box::new(agent_entry),
                default: Some(serde_json::json!([])),
                description: Some("Agents created or resumed at plugin startup.".to_owned()),
            },
        },
        Property {
            name: "configured-agent-identities".to_owned(),
            required: false,
            schema: Schema::Dict {
                values: Box::new(Schema::Object {
                    properties: Properties::try_from(vec![
                        required_string_property(
                            "id",
                            "Exact session id to create fresh or resume.",
                        ),
                        Property {
                            name: "resume".to_owned(),
                            required: true,
                            schema: Schema::Boolean {
                                default: None,
                                description: Some(
                                    "Resume existing persisted history instead of creating the session fresh."
                                        .to_owned(),
                                ),
                            },
                        },
                    ])
                    .expect("the launcher identity declaration carries unique keys"),
                    additional_properties: false,
                    description: Some(
                        "Launcher-selected session identity for the configured agent."
                            .to_owned(),
                    ),
                }),
                description: Some(
                    "Launcher-owned exact session identities keyed by the configured agent's `id`; set by the host before assembly, never by patch files."
                        .to_owned(),
                ),
            },
        },
    ])
}

/// The `fr-system-prompt` row: the dsh `dsh-system-prompt` presentation
/// switches plus the `dsh-agent-instructions` loader keys (the single
/// system-prompt plugin carries both faces).
fn system_prompt_row() -> Schema {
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

/// The `fr-tools` row (dsh `dsh-tools` Config): the presentation mode and
/// the PTC sub-call concurrency cap.
fn tools_row() -> Schema {
    object(vec![
        string_property(
            "mode",
            &["native", "ptc"],
            "native",
            "Model presentation: every visible schema, or only run_code plus the generated SDK prompt.",
        ),
        integer_property(
            "max-parallel-sub-calls",
            1,
            Some(MAX_SAFE_INTEGER),
            10,
            "Concurrency cap for a run_code program's overlapping sub-calls.",
        ),
    ])
}

/// The `fr-attachment` row (dsh `dsh-attachment-local` Config): the local
/// backend home, the image admission limits, and the normalized-image
/// store bounds the compression pipeline consumes.
fn attachment_row() -> Schema {
    object(vec![
        optional_string_property(
            "home",
            "Explicit harness home; omitted follows FR_HOME, then ~/.fly-rafter.",
        ),
        integer_property(
            "max-image-bytes",
            1,
            Some(MAX_SAFE_INTEGER),
            20_971_520,
            "Maximum encoded bytes accepted for one submitted image.",
        ),
        integer_property(
            "max-images-per-message",
            1,
            Some(MAX_SAFE_INTEGER),
            20,
            "Maximum image count accepted in one submitted message.",
        ),
        integer_property(
            "max-message-image-bytes",
            1,
            Some(MAX_SAFE_INTEGER),
            209_715_200,
            "Maximum aggregate encoded image bytes accepted in one submitted message.",
        ),
        integer_property(
            "max-image-pixels",
            1,
            Some(MAX_SAFE_INTEGER),
            64_000_000,
            "Maximum intrinsic width multiplied by height accepted for one submitted image.",
        ),
        integer_property(
            "max-image-dimension",
            1,
            Some(MAX_SAFE_INTEGER),
            8_192,
            "Maximum intrinsic width and maximum intrinsic height accepted for one submitted image.",
        ),
        integer_property(
            "normalized-image-max-pixels",
            1,
            Some(MAX_SAFE_INTEGER),
            4_194_304,
            "Total-pixel budget of the stored normalized image.",
        ),
        integer_property(
            "normalized-image-max-dimension",
            1,
            Some(MAX_SAFE_INTEGER),
            8_192,
            "Long-edge cap of the stored normalized image.",
        ),
        integer_property(
            "normalized-image-max-bytes",
            1,
            Some(MAX_SAFE_INTEGER),
            4_194_304,
            "Encoded-byte target of the stored normalized image.",
        ),
        integer_property(
            "image-compression-concurrency",
            1,
            Some(8),
            2,
            "Maximum simultaneous native image transformations per store.",
        ),
    ])
}

/// The `fr-approval` row (dsh `user-approval` Config): the session
/// policy a deployment starts from.
fn approval_row() -> Schema {
    object(vec![string_property(
        "policy",
        &["ask", "never"],
        "ask",
        "Approval policy for sessions without an `approval/policy` override; `never` auto-rejects every ask.",
    )])
}

/// The `fr-permission-presets` row (dsh `dsh-permission-presets` Config):
/// the preset table and the composition default.
fn permission_presets_row() -> Schema {
    let preset = object(vec![
        required_enum_property(
            "sandbox",
            &["read-only", "workspace-write", "danger-full-access"],
            "The sandbox/mode value the preset writes through.",
        ),
        required_enum_property(
            "approval",
            &["ask", "never"],
            "The approval/policy value the preset writes through.",
        ),
        optional_string_property("name", "Display label a client shows for this preset."),
        optional_string_property(
            "description",
            "One user-facing sentence on what the preset means.",
        ),
    ]);
    object(vec![
        Property {
            name: "presets".to_owned(),
            required: false,
            schema: Schema::Dict {
                values: Box::new(preset),
                description: Some(
                    "Preset table: name to sandbox/approval bundle; omission keeps the baked workspace-write and danger-full-access table."
                        .to_owned(),
                ),
            },
        },
        optional_string_property(
            "default-preset",
            "Default for new sessions; omission derives it from the composed sandbox and approval defaults.",
        ),
    ])
}

/// The `fr-sandbox` row (dsh `dsh-sandbox-policy` Config): the shared
/// default mode and the agentless fallback root.
fn sandbox_row() -> Schema {
    object(vec![
        string_property(
            "mode",
            &["read-only", "workspace-write", "danger-full-access"],
            "read-only",
            "File-sandbox mode a session starts from (the fail-safe default).",
        ),
        optional_string_property(
            "workspace-root",
            "Absolute fallback root for agentless calls and sessions without a cwd.",
        ),
        string_property(
            "backend",
            &["local", "ssh"],
            "local",
            "Confinement backend: the host-local platform runner chain or the remote SSH helper's sandbox provider.",
        ),
    ])
}

/// The `fr-session` row (dsh `dsh-session-persistence-jsonl` Config): the
/// optional explicit root and the listing concurrency.
fn session_row() -> Schema {
    object(vec![
        optional_string_property(
            "root",
            "Root directory for all session files; omission uses FR_SESSIONS_ROOT, then <FR_HOME>/sessions.",
        ),
        integer_property(
            "list-concurrency",
            1,
            Some(MAX_SAFE_INTEGER),
            3,
            "Maximum directory, header, and stat reads in flight across all concurrent listings.",
        ),
    ])
}

/// The `fr-guard-repeat-reminder` row (dsh `dsh-repeat-tool-reminder`
/// Config): the trigger ladder and the detailed-reminder argument cap.
fn repeat_reminder_row() -> Schema {
    object(vec![
        Property {
            name: "thresholds".to_owned(),
            required: false,
            schema: Schema::Array {
                items: Box::new(Schema::Integer {
                    min: Some(2),
                    max: None,
                    default: None,
                    description: None,
                }),
                default: Some(serde_json::json!([3, 5, 8])),
                description: Some(
                    "Consecutive-repeat counts that trigger a reminder; values below 2 are refused."
                        .to_owned(),
                ),
            },
        },
        integer_property(
            "arguments-preview-chars",
            1,
            Some(MAX_SAFE_INTEGER),
            500,
            "Maximum characters of canonical arguments quoted in the detailed reminder.",
        ),
    ])
}

/// The `fr-storage` row (dsh `dsh-storage-domain` Config): fr ships the
/// JSON backend only, so the default route is fixed.
fn storage_row() -> Schema {
    object(vec![string_property(
        "backend",
        &["json"],
        "json",
        "Default backend name for every domain without an explicit route.",
    )])
}

/// The `fr-credentials-local` row (dsh `dsh-credentials-local` Config):
/// the document location and hot-reload behavior, plus the host-injected
/// launch snapshot (never set by patch files).
fn credentials_local_row() -> Schema {
    let layer = || Schema::Dict {
        values: Box::new(Schema::String {
            candidates: Vec::new(),
            default: None,
            description: None,
        }),
        description: None,
    };
    object(vec![
        optional_string_property(
            "path",
            "Credentials document path; defaults to `.credentials.yaml` under the harness home.",
        ),
        optional_string_property(
            "dsh-home",
            "Harness home used when `path` is omitted; defaults to `$FR_HOME` or `~/.fly-rafter`.",
        ),
        boolean_default_property(
            "watch",
            true,
            "Watch the document and hot-publish external edits.",
        ),
        integer_property(
            "debounce-ms",
            0,
            None,
            100,
            "Watcher write-settle window in milliseconds.",
        ),
        Property {
            name: "launch-environment".to_owned(),
            required: false,
            schema: Schema::Object {
                properties: Properties::try_from(vec![
                    Property {
                        name: "process".to_owned(),
                        required: false,
                        schema: layer(),
                    },
                    Property {
                        name: "project".to_owned(),
                        required: false,
                        schema: layer(),
                    },
                    Property {
                        name: "user".to_owned(),
                        required: false,
                        schema: layer(),
                    },
                ])
                .expect("the launch-environment declaration carries unique keys"),
                additional_properties: false,
                description: Some(
                    "The host-injected frozen launch-environment layers; set by the host before assembly, never by patch files."
                        .to_owned(),
                ),
            },
        },
    ])
}

/// The timer bound as an integer (the fr-timeout constant is the single
/// source; the value is exactly representable).
const MAX_TIMER_DELAY_MS_I64: i64 = 2_147_483_647;

/// The `fr-webhook` row: dsh `WebhookRuntime` has no Config schema; the fr
/// rail accepts only the empty object so the loader's config validation and
/// catalog both carry the row without inventing keys.
fn webhook_row() -> Schema {
    object(vec![])
}

/// The `fr-webhook-github` row (dsh
/// `@deepseek-ai/dsh-webhook-github` Config 1:1, keys kebab-case).
fn webhook_github_row() -> Schema {
    object(vec![
        required_string_property(
            "source",
            "Non-empty trimmed adapter instance name carried to rules.",
        ),
        required_string_property(
            "path",
            "Exact absolute non-root route pathname without trailing slash, query, or fragment.",
        ),
        required_string_property(
            "secret-env",
            "Credential reference holding the GitHub webhook secret.",
        ),
        Property {
            name: "max-body-bytes".to_owned(),
            required: true,
            schema: Schema::Integer {
                min: Some(1),
                max: Some(9_007_199_254_740_991),
                default: None,
                description: Some(
                    "Positive raw request-body byte ceiling (safe-integer maximum).".to_owned(),
                ),
            },
        },
    ])
}

/// The `fr-hooks-claude-code` row (dsh
/// `@deepseek-ai/dsh-hooks-claude-code` Config 1:1, keys kebab-case).
fn hooks_claude_code_row() -> Schema {
    object(vec![
        required_string_property(
            "config-path",
            "Path to a Claude Code hooks.json or a settings file whose hooks key holds the config.",
        ),
        optional_string_property(
            "plugin-root",
            "Replaces ${CLAUDE_PLUGIN_ROOT} in command strings.",
        ),
        optional_string_property(
            "project-dir",
            "Replaces ${CLAUDE_PROJECT_DIR} in command strings and is exported as CLAUDE_PROJECT_DIR.",
        ),
        number_property(
            "default-timeout-ms",
            None,
            None,
            600_000.0,
            "Default per-hook timeout in milliseconds when a hook sets none.",
        ),
        number_property(
            "stderr-summary-max-chars",
            None,
            None,
            500.0,
            "Character cap for the hook/result event's persisted stderr summary.",
        ),
    ])
}

/// The `fr-hooks-codex` row (dsh `@deepseek-ai/dsh-hooks-codex` Config 1:1,
/// keys kebab-case).
fn hooks_codex_row() -> Schema {
    object(vec![
        required_string_property("config-path", "Path to a Codex hooks.json."),
        string_property(
            "model",
            &[],
            "",
            "The model name stamped on every hook payload.",
        ),
        number_property(
            "default-timeout-ms",
            None,
            None,
            600_000.0,
            "Default per-hook timeout in milliseconds when a hook sets none.",
        ),
        number_property(
            "stderr-summary-max-chars",
            None,
            None,
            500.0,
            "Character cap for the hook/result event's persisted stderr summary.",
        ),
    ])
}

/// The `fr-worktree` row (dsh `@deepseek-ai/dsh-experimental-worktree`
/// Config 1:1, keys kebab-case): the checkout pool, generated name
/// prefix, executables, and subprocess resource limits. The activation
/// re-validates the same bounds (positive safe integers up to the timer
/// ceiling does not fit `Schema::Integer`'s safe-integer default domain,
/// so the rail carries the number range and the copy re-checks).
fn worktree_row() -> Schema {
    object(vec![
        string_property(
            "directory",
            &[],
            ".agents/worktrees",
            "Relative checkout pool inside the source repository.",
        ),
        string_property(
            "name-prefix",
            &[],
            "worktree-",
            "Prefix for automatically generated branch and checkout names.",
        ),
        string_property(
            "git-command",
            &[],
            "git",
            "Executable name or absolute execution-world path of a Git release that honors GIT_NO_LAZY_FETCH.",
        ),
        string_property(
            "node-command",
            &[],
            "node",
            "Node executable used for sandboxed directory allocation.",
        ),
        number_property(
            "timeout-ms",
            Some(1.0),
            Some(2_147_483_647.0),
            60_000.0,
            "Deadline in milliseconds for one command.",
        ),
        number_property(
            "grace-ms",
            Some(1.0),
            Some(2_147_483_647.0),
            3_000.0,
            "Subprocess termination grace in milliseconds.",
        ),
        number_property(
            "max-output-bytes",
            Some(1.0),
            Some(2_147_483_647.0),
            65_536.0,
            "Maximum captured bytes per subprocess output stream.",
        ),
    ])
}

/// The `fr-workflow-ptc` row (dsh
/// `packages/workflow/workflow-ptc` Config 1:1, keys kebab-case).
fn workflow_ptc_row() -> Schema {
    object(vec![
        string_property(
            "provider",
            &[],
            "spawn",
            "Host-side subagent provider used by agent() calls.",
        ),
        integer_property(
            "max-concurrent-agents",
            0,
            Some(MAX_SAFE_INTEGER),
            0,
            "Concurrent agent() ceiling; 0 resolves from available CPU parallelism.",
        ),
        integer_property(
            "max-total-agents",
            1,
            Some(MAX_SAFE_INTEGER),
            1_000,
            "Total agent() calls one run may start (the runaway-loop backstop).",
        ),
        integer_property(
            "max-items-per-call",
            1,
            Some(MAX_SAFE_INTEGER),
            4_096,
            "Items accepted by one parallel() or pipeline() call.",
        ),
        integer_property(
            "sync-timeout-ms",
            1,
            Some(MAX_SAFE_INTEGER),
            5_000,
            "VM timeout for the script's initial synchronous slice, in milliseconds.",
        ),
    ])
}

/// The `fr-ssh` row (dsh `packages/ssh/ssh` Config 1:1, keys kebab-case).
fn ssh_row() -> Schema {
    let launch_node = object(vec![
        Property {
            name: "kind".to_owned(),
            required: true,
            schema: Schema::String {
                candidates: vec!["node-script".to_owned()],
                default: None,
                description: Some("Run the installed helper script.".to_owned()),
            },
        },
        required_string_property("node", "Absolute remote runtime executable."),
        optional_string_property("bootstrap-path", "Absolute remote PTC bootstrap path."),
        optional_string_property("bootstrap-hash", "Lowercase SHA-256 of the bootstrap path."),
    ]);
    let launch_executable = object(vec![Property {
        name: "kind".to_owned(),
        required: true,
        schema: Schema::String {
            candidates: vec!["executable".to_owned()],
            default: None,
            description: Some("Run the self-contained helper executable.".to_owned()),
        },
    }]);
    object(vec![
        required_string_property(
            "host",
            "OpenSSH host alias, including its existing user, key and known-host configuration.",
        ),
        Property {
            name: "launch".to_owned(),
            required: true,
            schema: Schema::Union {
                alternatives: vec![launch_node, launch_executable],
                default: None,
                description: Some(
                    "Explicit script or self-contained executable invocation.".to_owned(),
                ),
            },
        },
        required_string_property(
            "helper",
            "Absolute path to the installed, bundled helper entry.",
        ),
        required_string_property(
            "helper-hash",
            "Lowercase SHA-256 of that bundled helper; mismatches refuse the connection.",
        ),
        required_string_property("workspace", "Absolute remote default workspace."),
        integer_property(
            "request-timeout-ms",
            1,
            Some(2_147_483_647),
            30_000,
            "Connection and administrative-request deadline in milliseconds.",
        ),
        integer_property(
            "max-frame-bytes",
            1,
            Some(64 * 1024 * 1024),
            64 * 1024 * 1024,
            "Maximum JSON payload bytes per helper request or response.",
        ),
        integer_property(
            "max-pending",
            1,
            Some(128),
            128,
            "Maximum ordinary requests; heartbeat and bounded cleanup reserve capacity.",
        ),
        integer_property(
            "lease-ms",
            3_000,
            Some(600_000),
            30_000,
            "Remote helper heartbeat lease; loss of heartbeats starts remote cleanup.",
        ),
    ])
}

/// The `fr-tool-workflow` row (dsh
/// `packages/workflow/tool-workflow` Config 1:1, keys kebab-case).
fn tool_workflow_row() -> Schema {
    object(vec![
        string_property(
            "tool-name",
            &[],
            "workflow",
            "The model-facing tool name to register.",
        ),
        integer_property(
            "max-result-chars",
            1,
            Some(MAX_SAFE_INTEGER),
            50_000,
            "Rendered-result ceiling in characters; longer JSON is truncated with a notice.",
        ),
        boolean_default_property(
            "enable-run-in-background",
            true,
            "Expose run_in_background; disabled calls are also rejected.",
        ),
    ])
}

/// The `fr-tool-lsp` row (dsh `dsh-tool-lsp` Config): the result caps and
/// the tool-call timeout budget (the lsp tool moved to its own plugin, so
/// its config leaves the `fr-tools-builtin` namespace).
fn tool_lsp_row() -> Schema {
    object(vec![
        number_property(
            "max-locations",
            None,
            None,
            100.0,
            "Largest number of rendered locations before an omission marker.",
        ),
        number_property(
            "max-result-chars",
            None,
            None,
            16_000.0,
            "Largest complete rendered result in characters.",
        ),
        number_property(
            "timeout-ms",
            None,
            Some(2_147_483_647.0),
            60_000.0,
            "Tool-call timeout budget in ms.",
        ),
    ])
}

/// The `fr-lsp-stdio` row (dsh `dsh-lsp-stdio` Config): the provider table,
/// each entry one local language server plus its host bounds. Kebab-case
/// keys are the dsh camelCase config keys under the naming rule; the
/// plugin re-validates at setup (dual-side check) and rejects an empty
/// table at load (the schema cannot express non-emptiness).
fn lsp_stdio_row() -> Schema {
    let string_map = |description: &str| Schema::Dict {
        values: Box::new(Schema::String {
            candidates: Vec::new(),
            default: None,
            description: None,
        }),
        description: Some(description.to_owned()),
    };
    let server = object(vec![
        required_string_property(
            "command",
            "Executable to spawn (absolute, or resolved on PATH at load).",
        ),
        Property {
            name: "extension-to-language".to_owned(),
            required: true,
            schema: string_map("Lowercase leading-dot extension to LSP language id."),
        },
        Property {
            name: "args".to_owned(),
            required: false,
            schema: Schema::Array {
                items: Box::new(Schema::String {
                    candidates: Vec::new(),
                    default: None,
                    description: None,
                }),
                default: Some(serde_json::Value::Array(Vec::new())),
                description: Some("Arguments passed to the executable (no shell).".to_owned()),
            },
        },
        Property {
            name: "env".to_owned(),
            required: false,
            schema: string_map("Extra env vars merged on top of the scrubbed ambient env."),
        },
        Property {
            name: "initialization-options".to_owned(),
            required: false,
            schema: Schema::Any {
                description: Some("Static initialize options forwarded to the server.".to_owned()),
            },
        },
        Property {
            name: "configuration".to_owned(),
            required: false,
            schema: Schema::Any {
                description: Some(
                    "Static answer to every workspace/configuration item.".to_owned(),
                ),
            },
        },
        integer_property(
            "max-message-bytes",
            1,
            None,
            16_000_000,
            "Largest single framed message accepted from the server (bytes).",
        ),
        integer_property(
            "max-stderr-bytes",
            1,
            None,
            1_000_000,
            "Largest stderr tail retained for diagnostics (bytes).",
        ),
        integer_property(
            "max-document-bytes",
            1,
            None,
            4_000_000,
            "Largest source file this host will open (bytes).",
        ),
        integer_property(
            "shutdown-timeout-ms",
            1,
            Some(MAX_TIMER_DELAY_MS_I64),
            5_000,
            "Graceful shutdown/exit budget before escalation (ms).",
        ),
        integer_property(
            "kill-grace-ms",
            1,
            Some(MAX_TIMER_DELAY_MS_I64),
            2_000,
            "Request-cancel and SIGTERM to SIGKILL grace (ms).",
        ),
    ]);
    object(vec![Property {
        name: "servers".to_owned(),
        required: true,
        schema: Schema::Dict {
            values: Box::new(server),
            description: Some(
                "Non-empty provider-id to local server table (an empty table fails at load)."
                    .to_owned(),
            ),
        },
    }])
}

fn compaction_row() -> Schema {
    let mut model_policy_properties = vec![
        required_string_property("provider", "Registered provider route to match."),
        required_string_property("model", "Exact routed model id to match within provider."),
    ];
    model_policy_properties.extend(compaction_policy_properties());
    let mut properties = compaction_policy_properties();
    properties.push(Property {
        name: "model-policies".to_owned(),
        required: false,
        schema: Schema::Array {
            items: Box::new(object(model_policy_properties)),
            default: None,
            description: Some(
                "Exact provider/model overrides; duplicate targets fail plugin load.".to_owned(),
            ),
        },
    });
    properties.push(optional_boolean_property(
        "auto",
        "Enable automatic step-boundary pressure and overflow-recovery listeners. Defaults to true.",
    ));
    // The dsh compaction-tool-result-pruner, spill-local and spill-policy
    // package keys ride the one-crate namespace (PRD 4.5).
    properties.push(integer_property(
        "threshold-chars",
        1,
        Some(MAX_SAFE_INTEGER),
        8_192,
        "Prune when total tool-result text exceeds this many Unicode code points.",
    ));
    properties.push(integer_property(
        "head-chars",
        1,
        Some(MAX_SAFE_INTEGER),
        4_096,
        "Maximum leading Unicode code points retained by the pruner.",
    ));
    properties.push(integer_property(
        "tail-chars",
        1,
        Some(MAX_SAFE_INTEGER),
        1_024,
        "Maximum trailing Unicode code points retained by the pruner.",
    ));
    properties.push(optional_integer_property(
        "max-inline-tokens",
        0,
        "Maximum estimated tokens in a retained result; omission disables spill retention.",
    ));
    properties.push(optional_string_property(
        "spill-root",
        "Root directory for spill files; omission uses a private per-process temp directory.",
    ));
    properties.push(integer_property(
        "cleanup-period-days",
        0,
        Some(MAX_SAFE_INTEGER),
        30,
        "Age in days after which a spill file is eligible for the startup cleanup sweep; 0 disables cleanup.",
    ));
    object(properties)
}

/// The nine compaction policy fields shared by the top-level defaults and
/// each exact-target override (the dsh `CompactionPolicyConfig` fields; the
/// schemastery declares no defaults — resolution owns them).
fn compaction_policy_properties() -> Vec<Property> {
    vec![
        optional_unbounded_number_property(
            "threshold-ratio",
            "Window fraction for pressure; capped at context window minus reserved output and headroom tokens. Defaults to 0.8.",
        ),
        optional_integer_property(
            "headroom-tokens",
            0,
            "Additional pressure headroom beyond the routed output reservation. Non-negative integer; defaults to 65536.",
        ),
        optional_unbounded_number_property(
            "retain-ratio",
            "Recent context retained as a fraction of context window minus reserved output tokens. Defaults to 0.16.",
        ),
        optional_integer_property(
            "retain-tokens",
            0,
            "Absolute recent-context budget; mutually exclusive with retain-ratio.",
        ),
        optional_string_property(
            "summarization-provider",
            "Summary provider; set together with summarization-model, or inherit the conversation target.",
        ),
        optional_string_property(
            "summarization-model",
            "Summary model; set together with summarization-provider, or inherit the conversation target.",
        ),
        optional_integer_property(
            "max-tokens",
            1,
            "Provider generation cap for summarization. Defaults to the resolved headroom; an explicit cap must be positive.",
        ),
        optional_integer_property(
            "compaction-retries",
            0,
            "Extra attempts after the first compaction when pressure remains above threshold. Defaults to 1.",
        ),
        optional_integer_property(
            "max-overflow-retries",
            0,
            "Maximum retries after canonical context overflow; 0 disables recovery. Defaults to 1.",
        ),
    ]
}

/// The dsh `Number.MAX_SAFE_INTEGER` bound (2^53-1; the jobs-local group's
/// upper bounds).
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// Builds one object declaration with unique keys (a duplicate is a
/// programmer error caught at the first lookup).
fn object(properties: Vec<Property>) -> Schema {
    let properties =
        Properties::try_from(properties).expect("the registry declarations carry unique keys");
    Schema::Object {
        properties,
        additional_properties: false,
        description: None,
    }
}

/// One integer property with a range and a default (the dsh
/// `z.number().step(1).min().max().default()` rows).
fn integer_property(
    name: &str,
    min: i64,
    max: Option<i64>,
    default: i64,
    description: &str,
) -> Property {
    Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::Integer {
            min: Some(min),
            max,
            default: Some(default),
            description: Some(description.to_owned()),
        },
    }
}

/// One number property with a range and a default.
fn number_property(
    name: &str,
    min: Option<f64>,
    max: Option<f64>,
    default: f64,
    description: &str,
) -> Property {
    Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::Number {
            min,
            max,
            default: Some(Finite::try_from(default).expect("the registry defaults are finite")),
            description: Some(description.to_owned()),
        },
    }
}

/// One optional number property with a lower bound and no default (the dsh
/// `z.number().min(1)` optional rows).
fn optional_number_property(name: &str, description: &str) -> Property {
    Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::Number {
            min: Some(1.0),
            max: None,
            default: None,
            description: Some(description.to_owned()),
        },
    }
}

/// One optional number property without bounds or default (the dsh
/// `z.number()` raw rows; range discipline belongs to resolution).
fn optional_unbounded_number_property(name: &str, description: &str) -> Property {
    Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::Number {
            min: None,
            max: None,
            default: None,
            description: Some(description.to_owned()),
        },
    }
}

/// One optional boolean property without a default (the dsh `z.boolean()`
/// raw rows).
fn optional_boolean_property(name: &str, description: &str) -> Property {
    Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::Boolean {
            default: None,
            description: Some(description.to_owned()),
        },
    }
}

/// One enumeration string property with a default (the dsh
/// `z.union([...]).default()` rows).
fn string_property(name: &str, candidates: &[&str], default: &str, description: &str) -> Property {
    Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::String {
            candidates: candidates
                .iter()
                .map(|candidate| (*candidate).to_owned())
                .collect(),
            default: Some(default.to_owned()),
            description: Some(description.to_owned()),
        },
    }
}

/// One free-form string property without a default (the dsh required
/// string rows; the requiredness rides the wrapping `Property.required`).
fn required_string_property(name: &str, description: &str) -> Property {
    Property {
        name: name.to_owned(),
        required: true,
        schema: Schema::String {
            candidates: Vec::new(),
            default: None,
            description: Some(description.to_owned()),
        },
    }
}

/// One required enumeration string property without a default (the dsh
/// `z.union([...]).required()` rows; requiredness rides the wrapping
/// `Property.required`).
fn required_enum_property(name: &str, candidates: &[&str], description: &str) -> Property {
    Property {
        name: name.to_owned(),
        required: true,
        schema: Schema::String {
            candidates: candidates
                .iter()
                .map(|candidate| (*candidate).to_owned())
                .collect(),
            default: None,
            description: Some(description.to_owned()),
        },
    }
}

/// One optional enumeration string property without a default (the dsh
/// `z.union([...])` optional rows).
fn optional_enum_property(name: &str, candidates: &[&str], description: &str) -> Property {
    Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::String {
            candidates: candidates
                .iter()
                .map(|candidate| (*candidate).to_owned())
                .collect(),
            default: None,
            description: Some(description.to_owned()),
        },
    }
}

/// One optional integer property with a lower bound and no default (the
/// dsh `z.number().step(1).min(1)` optional rows).
fn optional_integer_property(name: &str, min: i64, description: &str) -> Property {
    Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::Integer {
            min: Some(min),
            max: None,
            default: None,
            description: Some(description.to_owned()),
        },
    }
}

/// One nested config-group property (the 16f ruling: the new web
/// package groups ride as sub-objects while the 16c-16e keys stay
/// flat).
fn group_property(name: &str, description: &str, properties: Vec<Property>) -> Property {
    Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::Object {
            properties: Properties::try_from(properties)
                .expect("the registry declarations carry unique keys"),
            additional_properties: false,
            description: Some(description.to_owned()),
        },
    }
}

/// One boolean property without a default (the dsh `z.boolean().required()`
/// rows; the requiredness rides the wrapping `Property.required`).
fn boolean_property(name: &str, description: &str) -> Property {
    Property {
        name: name.to_owned(),
        required: true,
        schema: Schema::Boolean {
            default: None,
            description: Some(description.to_owned()),
        },
    }
}

/// One boolean property with a declared default (the dsh
/// `z.boolean().default()` rows; optional, null falls back to the default).
fn boolean_default_property(name: &str, default: bool, description: &str) -> Property {
    Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::Boolean {
            default: Some(default),
            description: Some(description.to_owned()),
        },
    }
}

/// One free-form string property without a default (the dsh
/// `z.string().required(false)` rows; absent stays absent).
fn optional_string_property(name: &str, description: &str) -> Property {
    Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::String {
            candidates: Vec::new(),
            default: None,
            description: Some(description.to_owned()),
        },
    }
}

/// One optional unbounded number property without a default (the dsh
/// `z.number()` optional rows — the preset `order` sort key, which dsh
/// reads unbounded and defaults to `Infinity`).
fn optional_any_number_property(name: &str, description: &str) -> Property {
    Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::Number {
            min: None,
            max: None,
            default: None,
            description: Some(description.to_owned()),
        },
    }
}

/// One optional free-form array property (the dsh
/// `z.array(z.record(...))` rows whose element shape the consuming
/// plugin audits itself — the preset `plugins` list, whose structural
/// audit lives in fr-agent-preset's `entryListProblem`).
fn optional_any_array_property(name: &str, description: &str) -> Property {
    Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::Array {
            items: Box::new(Schema::Any { description: None }),
            default: None,
            description: Some(description.to_owned()),
        },
    }
}

/// One optional string-array property (the dsh `z.array(z.string())`
/// optional rows; absent stays absent).
fn optional_string_array_property(name: &str, description: &str) -> Property {
    Property {
        name: name.to_owned(),
        required: false,
        schema: Schema::Array {
            items: Box::new(Schema::String {
                candidates: Vec::new(),
                default: None,
                description: None,
            }),
            default: None,
            description: Some(description.to_owned()),
        },
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod ptc_row_tests;

#[cfg(test)]
mod rail_defaults_tests;

#[cfg(test)]
mod shell_group_tests;

#[cfg(test)]
mod lsp_stdio_rail_tests;
