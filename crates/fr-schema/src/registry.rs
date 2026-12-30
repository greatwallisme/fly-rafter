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

use crate::schema::Finite;
use crate::schema::Properties;
use crate::schema::Property;
use crate::schema::Schema;
use std::sync::OnceLock;

mod rows_agent;
use rows_agent::{
    acp_row, agent_default_model_row, agent_loop_row, agent_preset_row, auxiliary_model_row,
    auxiliary_model_slot_row, latest_reminder_row, llm_deepseek_row, llm_provider_row,
    llm_retry_row, mcp_manager_row, mcp_manager_server_row, projection_cache_row, ptc_row, sdk_row,
    session_title_first_prompt_row, session_title_row, subagent_acp_row, subagent_row,
    system_prompt_row, terminal_panel_row, tui_row,
};
mod rows_tools;
use rows_tools::{
    attachment_row, lsp_stdio_row, time_context_row, tool_lsp_row, tool_workflow_row, tools_row,
    working_directory_row,
};
mod rows_runtime;
use rows_runtime::{
    approval_row, compaction_row, credentials_local_row, permission_presets_row, sandbox_row,
    session_row, session_search_row, storage_row, worktree_row,
};
mod rows_web;
use rows_web::{
    hooks_claude_code_row, hooks_codex_row, web_connection_row, web_gateway_row, web_row,
    webhook_github_row, webhook_row,
};
mod rows_misc;
use rows_misc::{changes_row, feedback_row, repeat_reminder_row, ssh_row, workflow_ptc_row};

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
                boolean_default_property(
                    "fs-observation-policy",
                    false,
                    "Require an authoritative prior read before write/edit/delete/apply_patch (the dsh fs-observation-policy row, disabled in the shipped bundles).",
                ),
                number_property(
                    "default-max-goal-rounds",
                    None,
                    None,
                    256.0,
                    "Total rounds used when a create request omits its own cap.",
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
                integer_property(
                    "inline-output-bytes",
                    0,
                    Some(MAX_SAFE_INTEGER),
                    2048,
                    "Largest complete completion notice, in UTF-8 bytes, that carries the job's output and final result inline; 0 never inlines.",
                ),
                boolean_property(
                    "allow-parallel-in-progress",
                    "Whether several todos may be in_progress at once; false restores single-active discipline.",
                ),
                group_property(
                    "reminder",
                    "Advisory stale-list reminder policy for the todo tool; disabled by default until opted in.",
                    vec![
                        boolean_default_property(
                            "enabled",
                            false,
                            "Whether to inject stale-list update reminders on accepted steps.",
                        ),
                        integer_property(
                            "interval-steps",
                            1,
                            Some(MAX_SAFE_INTEGER),
                            64,
                            "Completed model steps between reminders.",
                        ),
                        integer_property(
                            "max-reminder-chars",
                            MIN_TODO_REMINDER_CHARS,
                            Some(MAX_SAFE_INTEGER),
                            16_384,
                            "Maximum characters in one complete model-visible reminder.",
                        ),
                    ],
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
                            10.0,
                            "Upper bound on sources returned by one `web_search` call.",
                        ),
                        number_property(
                            "search-max-queries",
                            None,
                            None,
                            10.0,
                            "Upper bound on queries accepted by one `web_search` call.",
                        ),
                        number_property(
                            "search-summary-max-chars",
                            None,
                            None,
                            800.0,
                            "Cap on each source summary in `web_search` output, in characters.",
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
                        integer_property(
                            "search-requests-per-second",
                            1,
                            None,
                            5,
                            "Most Search API requests started in any one-second window; the service's account-wide 5 QPS limit.",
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
        ("fr-auxiliary-model", auxiliary_model_row()),
        ("fr-latest-reminder", latest_reminder_row()),
        ("fr-mcp-manager", mcp_manager_row()),
        ("fr-mcp-manager-server", mcp_manager_server_row()),
        ("fr-terminal-panel", terminal_panel_row()),
        ("fr-auxiliary-model-slot", auxiliary_model_slot_row()),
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
        ("fr-session-store", session_row()),
        ("fr-session-search-sqlite", session_search_row()),
        ("fr-guard-repeat-reminder", repeat_reminder_row()),
        ("fr-storage", storage_row()),
        (
            "fr-schedule",
            object(vec![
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
                    "new-session-interval-seconds",
                    60,
                    Some(604_800),
                    60,
                    "Shortest spacing, in seconds, from the occurrence of one delivery to the next delivery of one task whose target creates a Session at every delivery.",
                ),
            ]),
        ),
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
        ("fr-ide", object(vec![])),
        ("fr-web", web_row()),
        ("fr-web-connection", web_connection_row()),
        ("fr-web-gateway", web_gateway_row()),
        ("fr-feedback", feedback_row()),
        ("fr-changes", changes_row()),
        ("fr-agent-preset", agent_preset_row()),
    ]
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

/// The timer bound as an integer (the fr-timeout constant is the single
/// source; the value is exactly representable).
const MAX_TIMER_DELAY_MS_I64: i64 = 2_147_483_647;

/// The dsh `Number.MAX_SAFE_INTEGER` bound (2^53-1; the jobs-local group's
/// upper bounds).
const MAX_SAFE_INTEGER: i64 = 9_007_199_254_740_991;

/// The todo reminder's minimum character cap (the dsh `MIN_REMINDER_CHARS`
/// value: the fixed prefix, truncation marker, and suffix joined with
/// newlines; fr-tools-builtin's `todo_reminder::MIN_REMINDER_CHARS` carries
/// the same constant, pinned by the fr-schema test).
const MIN_TODO_REMINDER_CHARS: i64 = 702;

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
