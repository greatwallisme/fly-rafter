# Fly Rafter Tool Catalog

> Generated from the live headless composition (`tools` service `METHOD_LIST_ALL`) by `generated_docs_replay_without_drift`. DO NOT EDIT.
>
> Regenerate with `FR_CATALOG_WRITE=1 cargo test -p fr --test quality_scope_gates generated_docs_replay_without_drift`.
>
> Dormant plugin rows (`worktree`, `tool-worktree`) are not listed; a deployment patch enables them (PRD 19.2 条 55/134).

Tools: 47.

## `lsp`

Query a language server for precise code navigation. operation is one of goToDefinition, findReferences, goToImplementation, hover. line and character are one-based UTF-16 cursor coordinates. findReferences includes the declaration.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `operation` | string | 是 | — | goToDefinition, findReferences, goToImplementation, hover | goToDefinition, findReferences, goToImplementation, or hover. |
| `file_path` | string | 是 | — | — | The source file to query, relative to the workspace or absolute. |
| `line` | number | 是 | — | — | One-based line of the cursor. |
| `character` | number | 是 | — | — | One-based UTF-16 column of the cursor. |

输出 schema：有。

## `bash`

Execute a bash command (`bash -c`) and return its stdout/stderr. Each call runs in a fresh shell; pass `workdir` instead of using `cd`. Managed `$FR_*` variables expose current harness environment facts. Long output is truncated to its tail; the full output is saved to a file whose path is reported when available. Provide `description` before `command` in the arguments. Before any delete or move, verify that the resolved absolute target path is the intended one; never run it against a computed path you have not checked. An unset variable expands to an empty string, so guard variables in such paths with `${VAR:?}`. Commands may run under a file sandbox; a blocked file operation is reported as `[sandbox: file access denied under <mode> mode]`, a policy denial: do not retry another way.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `description` | string | 是 | — | — | Clear, concise description of what this command does in active voice, 5-10 words (shown in the UI). Examples: "ls" → "List files in current directory"; "git status" → "Show working tree status"; "npm install" → "Install package dependencies". |
| `command` | string | 是 | — | — | The bash command to execute. |
| `timeoutMs` | number | 否 | — | — | Timeout in milliseconds. The executor applies its configured default and cap; on expiry the command moves to the background as a job instead of being killed. |
| `workdir` | string | 否 | — | — | Working directory for this command. Defaults to the session workspace; a relative path is resolved against it. |
| `run_in_background` | boolean | 否 | — | — | Run in the background and return a job id immediately (collect with job_output, stop with job_kill). No timeout applies. |
| `sandbox_permissions` | string | 否 | — | workspace-write, danger-full-access | The narrowest wider sandbox mode for a one-shot retry of the exact command the sandbox just denied; the retry asks the user for approval. |
| `justification` | string | 否 | — | — | Required with sandbox_permissions: one sentence for the user explaining why this exact command needs the wider access. Use the language of the user’s current request. |

输出 schema：有。

## `pwsh`

Under the Windows sandbox, read-only pwsh runs in PowerShell ConstrainedLanguage mode, while workspace-write stays in FullLanguage unless host policy says otherwise. In read-only, prefer cmdlets and core types (`[string]`, `[datetime]`, `[regex]`, `[guid]`); .NET static calls (`[System.IO.*]::`, `[math]::`), `Add-Type`, COM objects, and reflection fail with "only core types" errors. `-f` formatting, property access, and core cmdlets work. In both confined modes, programs cannot open named pipes, so a command that captures another program's output through piped stdio (Node.js `child_process.spawn`/`exec` with the default `stdio: 'pipe'`) fails with EPERM, while `stdio: 'inherit'` and `stdio: 'ignore'` spawns work and PowerShell's own pipelines are unaffected. That EPERM is the documented boundary: do not retry the command another way — escalate the exact command once or restructure it to avoid capturing output.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `description` | string | 是 | — | — | Clear, concise description of what this command does in active voice, 5-10 words (shown in the UI). Examples: "ls" → "List files in current directory"; "git status" → "Show working tree status"; "Get-Process" → "List running processes". |
| `command` | string | 是 | — | — | The PowerShell command to execute. |
| `timeoutMs` | number | 否 | — | — | Timeout in milliseconds. The executor applies its configured default and cap; on expiry the command moves to the background as a job instead of being killed. |
| `workdir` | string | 否 | — | — | Working directory for this command. Defaults to the session workspace; a relative path is resolved against it. |
| `run_in_background` | boolean | 否 | — | — | Run in the background and return a job id immediately (collect with job_output, stop with job_kill). No timeout applies. |
| `sandbox_permissions` | string | 否 | — | workspace-write, danger-full-access | The narrowest wider sandbox mode for a one-shot retry of the exact command the sandbox just denied; the retry asks the user for approval. |
| `justification` | string | 否 | — | — | Required with sandbox_permissions: one sentence for the user explaining why this exact command needs the wider access. Use the language of the user’s current request. |

输出 schema：有。

## `read`

Read a UTF-8 text file and return line-numbered content.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `file_path` | string | 是 | — | — | Path to read, resolved by the filesystem backend. |
| `offset` | number | 否 | — | — | 1-based first line to return. Defaults to 1. |
| `limit` | number | 否 | — | — | Maximum number of lines to return. Defaults to 2000. |

输出 schema 顶层键：path, offset, lines, totalLines。

## `write`

Create or fully replace a UTF-8 text file.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `file_path` | string | 是 | — | — | Path to write, resolved by the filesystem backend. Provide `file_path` before `content` in the arguments. |
| `content` | string | 是 | — | — | Full UTF-8 text content to write. |
| `sandbox_permissions` | string | 否 | — | workspace-write, danger-full-access | The narrowest wider sandbox mode for a one-shot retry of the exact operation the sandbox just denied; the retry asks the user for approval. |
| `justification` | string | 否 | — | — | Required with sandbox_permissions: one sentence for the user explaining why this exact file operation needs the wider access. Use the language of the user’s current request. |

输出 schema 顶层键：path, operation, before, after。

## `edit`

Edit an existing UTF-8 text file by replacing literal text.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `file_path` | string | 是 | — | — | Path to edit, resolved by the filesystem backend. Provide `file_path` before `old_string` and `new_string` in the arguments. |
| `old_string` | string | 是 | — | — | Literal text to replace. |
| `new_string` | string | 是 | — | — | Literal replacement text. Use an empty string to delete the match. |
| `replace_all` | boolean | 否 | — | — | Replace all matches. Defaults to false; when false, old_string must appear exactly once. |
| `sandbox_permissions` | string | 否 | — | workspace-write, danger-full-access | The narrowest wider sandbox mode for a one-shot retry of the exact operation the sandbox just denied; the retry asks the user for approval. |
| `justification` | string | 否 | — | — | Required with sandbox_permissions: one sentence for the user explaining why this exact file operation needs the wider access. Use the language of the user’s current request. |

输出 schema 顶层键：path, before, after。

## `glob`

Find files, not directories, whose paths match a glob pattern, including hidden and ignored files. Returns up to 100 paths in modification-time order; a larger result keeps the first paths and reports where the complete list was saved.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `pattern` | string | 是 | — | — | Glob pattern to match file paths against (e.g. "**/*.ts", "src/**/*.test.js"). A pattern with no "/" matches the basename at any depth, so "*" and "*.ts" both search the whole tree; include a separator to anchor the depth. |
| `path` | string | 否 | — | — | Directory to search in. Defaults to the session workspace; a relative path resolves against it. |

输出 schema 顶层键：root, paths。

## `grep`

Search file contents with a ripgrep regular expression. Returns matching lines with line numbers, grouped by file. Returns up to 250 matches; a larger result reports where the complete match list was saved.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `pattern` | string | 是 | — | — | Regular expression to search for (ripgrep syntax). |
| `path` | string | 否 | — | — | File or directory to search. Defaults to the session workspace; a relative path resolves against it. |
| `include` | string | 否 | — | — | One glob filter for which files to search (e.g. "*.ts", "*.{js,jsx}"). Not a list; negation is not supported. |

输出 schema 顶层键：matches。

## `apply_patch`

Create, update, delete, or move UTF-8 text files with one patch; prefer it over multiple edit calls when a change spans several files or separated regions.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `input` | string | 是 | — | — | Patch text: start with *** Begin Patch and end with *** End Patch. Use *** Add File: path with + lines; *** Update File: path, optionally followed by *** Move to: path, with @@ or @@ context and space-prefixed context, + added, or - removed lines; *** End of File anchors the last hunk to the file end. Use *** Delete File: path to delete. Paths are relative to the Session working directory. |
| `sandbox_permissions` | string | 否 | — | workspace-write, danger-full-access | The narrowest wider sandbox mode for a one-shot retry of the exact operation the sandbox just denied; the retry asks the user for approval. |
| `justification` | string | 否 | — | — | Required with sandbox_permissions: one sentence for the user explaining why this exact file operation needs the wider access. Use the language of the user’s current request. |

输出 schema 顶层键：phase, cancelled, operations, affectedPaths。

## `read_image`

Read a PNG/JPEG/WebP/GIF file and return the image itself. Large images are downscaled automatically; do not install image libraries or create thumbnails to inspect an image.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `file_path` | string | 是 | — | — | Path to the image file, resolved by the filesystem backend. |

输出 schema 顶层键：path, image。

## `todo_write`

Record and update a task list to plan multi-step work and show progress; skip it for trivial single-step tasks. Add one todo per concrete step before you start. While work remains, keep the todos being worked on `in_progress`, several only when work runs in parallel. Mark each todo `completed` as soon as it is done.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `todos` | array | 是 | — | — | The COMPLETE task list, replacing any previous list. |

输出 schema 顶层键：todos, counts。

## `present`

Declare existing files as final deliverables for the user. Use it when the user needs a separate file, especially Office documents, spreadsheets, and slide decks; prefer your final response when that suffices. The user opens the current files; their contents are not copied.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `files` | array | 是 | — | — | Usually the 1-2 most important deliverables; at most 4 per call. |

输出 schema 顶层键：turn, files。

## `get_goal`

Read the current session goal, including the id and revision that update_goal requires.

该工具没有输入参数。

输出 schema：有。

## `create_goal`

Create a persisted goal that keeps this session working across automatic continuation rounds. Use it when the direct human request is a long-running objective, even if the user did not say "goal"; not for single-turn work.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `objective` | string | 是 | — | — | The concrete completion objective inferred from the direct human request. |
| `max_goal_rounds` | number | 否 | — | — | Optional positive safe-integer limit on automatic continuation rounds. |

输出 schema：有。

## `update_goal`

Update the current goal.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `goal_id` | string | 是 | — | — | Exact id returned by get_goal. |
| `revision` | number | 是 | — | — | Exact positive revision returned by get_goal. |
| `action` | string | 是 | — | edit, pause, resume, complete, blocked | edit, pause, and resume require a direct top-level human request. complete and blocked are also allowed during an automatic continuation of this goal; blocked is rejected before the configured minimum round count. |
| `objective` | string | 否 | — | — | Replacement objective; valid only with action edit. |
| `max_goal_rounds` | number | 否 | — | — | Replacement cap; valid only with action edit. |
| `blocked_reason` | string | 否 | — | — | Required only with action blocked: the concrete condition that persisted across rounds and blocks progress. |

输出 schema：有。

## `job_output`

Read a background job: output since the previous read for stream jobs, or the result of a finished final-output job.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `job_id` | string | 是 | — | — | Job id returned by the tool that started the background work. |
| `wait` | boolean | 否 | — | — | Block until the job finishes or the timeout expires; a timed-out wait leaves the job running. Defaults to false. |
| `timeout_ms` | number | 否 | — | — | Max wait in milliseconds with wait: true. Defaults to and is capped by configuration. |

输出 schema 顶层键：text, job。

## `job_list`

List your background jobs (running and finished) with their ids, kinds, and statuses.

该工具没有输入参数。

输出 schema：有。

## `job_kill`

Request cancellation of a running background job.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `job_id` | string | 是 | — | — | Job id returned by the tool that started the background work. |
| `reason` | string | 否 | — | — | Optional short reason, recorded in the log and forwarded to the job. |

输出 schema 顶层键：outcome, job。

## `schedule_create`

Create a reminder in the current session that delivers prompt when it becomes due. Supply exactly one timing parameter: after_seconds, at, every_seconds, daily, weekly, or cron. Local times that do not exist in the zone are skipped; repeated local times fire once, at the earlier instant. After downtime, a recurring reminder delivers only its latest missed occurrence. Delivery can repeat after a crash.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `prompt` | string | 是 | — | — | Reminder content to present when the target becomes due. |
| `title` | string | 是 | — | — | Concise task name in the user's language, at most 120 characters. Name only the core action and subject; keep essential target identifiers such as PR numbers and branch names. Do not include execution frequency (e.g. daily, hourly), scheduled dates/times, time zones, task status, or configuration and execution details (e.g. read-only mode, profile-tag filters), even when embedded in the requested or existing title. Do not append parenthetical notes. Put scheduling information in the timing parameters and execution instructions in prompt. |
| `after_seconds` | number | 否 | — | — | Delay in whole seconds. |
| `every_seconds` | number | 否 | — | — | Fixed-rate interval in whole seconds, at least 60, aligned to the creation time; changing it with schedule_update re-aligns it to the save time. |
| `daily` | object | 否 | — | — | Every day at a local time. |
| `daily.time` | string | 是 | — | — | HH:mm:ss with optional 1-3 fractional digits, for example 23:00:00. |
| `daily.time_zone` | string | 是 | — | — | UTC or IANA Area/Location, for example Asia/Shanghai. |
| `weekly` | object | 否 | — | — | On the given weekdays at a local time. |
| `weekly.time` | string | 是 | — | — | HH:mm:ss with optional 1-3 fractional digits, for example 09:00:00. |
| `weekly.time_zone` | string | 是 | — | — | UTC or IANA Area/Location, for example Asia/Shanghai. |
| `weekly.weekdays` | array | 是 | — | — | ISO weekdays, Monday 1 through Sunday 7, without repetitions. |
| `cron` | object | 否 | — | — | Five-field Vixie cron expression in a time zone. |
| `cron.expression` | string | 是 | — | — | minute hour day-of-month month day-of-week, for example "*/15 9-17 * * 1-5". When both day fields are restricted, a date matches if either one matches. |
| `cron.time_zone` | string | 是 | — | — | UTC or IANA Area/Location, for example Asia/Shanghai. |
| `at` | object 或 string | 否 | — | — | Absolute target: an RFC 3339 date-time with offset, or a local date, time, and IANA time_zone. |

输出 schema：有。

## `schedule_list`

List the active reminders in the current session.

该工具没有输入参数。

输出 schema：有。

## `schedule_delete`

Delete a reminder in the current session, active or inactive. Deletion does not retract a reminder message that is already queued.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `id` | string | 是 | — | — | Exact schedule id. |

输出 schema：有。

## `schedule_update`

Change a reminder in place, keeping its id. Supply a new title, prompt, or at most one timing parameter; omitted fields keep their stored values. To change a relative delay, create a new reminder.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `id` | string | 是 | — | — | Schedule id returned by schedule_list. |
| `title` | string | 否 | — | — | New task name; follow the schedule_create title rules. |
| `prompt` | string | 否 | — | — | New reminder content. |
| `every_seconds` | number | 否 | — | — | Fixed-rate interval in whole seconds, at least 60, aligned to the creation time; changing it with schedule_update re-aligns it to the save time. |
| `daily` | object | 否 | — | — | Every day at a local time. |
| `daily.time` | string | 是 | — | — | HH:mm:ss with optional 1-3 fractional digits, for example 23:00:00. |
| `daily.time_zone` | string | 是 | — | — | UTC or IANA Area/Location, for example Asia/Shanghai. |
| `weekly` | object | 否 | — | — | On the given weekdays at a local time. |
| `weekly.time` | string | 是 | — | — | HH:mm:ss with optional 1-3 fractional digits, for example 09:00:00. |
| `weekly.time_zone` | string | 是 | — | — | UTC or IANA Area/Location, for example Asia/Shanghai. |
| `weekly.weekdays` | array | 是 | — | — | ISO weekdays, Monday 1 through Sunday 7, without repetitions. |
| `cron` | object | 否 | — | — | Five-field Vixie cron expression in a time zone. |
| `cron.expression` | string | 是 | — | — | minute hour day-of-month month day-of-week, for example "*/15 9-17 * * 1-5". When both day fields are restricted, a date matches if either one matches. |
| `cron.time_zone` | string | 是 | — | — | UTC or IANA Area/Location, for example Asia/Shanghai. |
| `at` | object 或 string | 否 | — | — | Absolute target: an RFC 3339 date-time with offset, or a local date, time, and IANA time_zone. |

输出 schema：有。

## `ask_user_question`

Ask the user a concise question when you need confirmation, a choice, or missing information before proceeding.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `questions` | array | 是 | — | — | Questions to ask the user before continuing. |

输出 schema 顶层键：answers。

## `exit_plan_mode`

Use only in plan mode. Present your plan for the user's review and, on approval, leave plan mode. The user may approve (carry out the plan from your next step) or keep planning — their feedback comes back in the tool result; revise and present again.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `plan` | string | 是 | — | — | The complete plan, as markdown, starting with a # heading that names it. |

输出 schema 顶层键：approved。

## `session_search`

Search titles, prompts, responses, thinking, and tool activity of prior sessions in the caller workspace and return one representative match per session.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `query` | string | 是 | — | — | Full-text query over prior session history. Every word must appear in the text, ignoring case; quote words to match them as one phrase. |
| `session_ids` | array | 否 | — | — | Optional session ids to include. |
| `created_at_from` | string | 否 | — | — | Inclusive timezone-qualified ISO 8601 creation-time lower bound. |
| `created_at_to` | string | 否 | — | — | Inclusive timezone-qualified ISO 8601 creation-time upper bound. |
| `parent_session_ids` | array | 否 | — | — | Optional direct parent session ids. |
| `include_root_sessions` | boolean | 否 | — | — | Include sessions with no parent in the parent filter. |
| `fields` | array | 否 | — | — | Fields to search: session titles, user prompts, assistant responses, assistant thinking, tool calls, or tool results. Omit for the default fields. A field this deployment does not index is skipped; asking only for unindexed fields is an error that lists the indexed ones. |
| `event_seq_from` | integer | 否 | — | — | Inclusive event sequence lower bound. |
| `event_seq_to` | integer | 否 | — | — | Inclusive event sequence upper bound. |
| `event_time_from` | string | 否 | — | — | Inclusive timezone-qualified ISO 8601 event-time lower bound. |
| `event_time_to` | string | 否 | — | — | Inclusive timezone-qualified ISO 8601 event-time upper bound. |

输出 schema：有。

## `session_event_search`

Search titles, prompts, responses, thinking, and tool activity in one authorized session; the current session excludes the step performing this call.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `session_id` | string | 否 | — | — | Target session id. Omit for the current session. |
| `query` | string | 是 | — | — | Full-text query over the target session. Every word must appear in the text, ignoring case; quote words to match them as one phrase. |
| `fields` | array | 否 | — | — | Fields to search: session titles, user prompts, assistant responses, assistant thinking, tool calls, or tool results. Omit for the default fields. A field this deployment does not index is skipped; asking only for unindexed fields is an error that lists the indexed ones. |
| `seq_from` | integer | 否 | — | — | Inclusive event sequence lower bound. |
| `seq_to` | integer | 否 | — | — | Inclusive event sequence upper bound. |
| `time_from` | string | 否 | — | — | Inclusive timezone-qualified ISO 8601 event-time lower bound. |
| `time_to` | string | 否 | — | — | Inclusive timezone-qualified ISO 8601 event-time upper bound. |

输出 schema：有。

## `session_trace`

Read the authorized session lineage around one session, including complete visible ancestor and descendant relationships.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `session_id` | string | 否 | — | — | Target session id. Omit for the current session. |

输出 schema：有。

## `session_event_trace`

Read every direct replacement and relationship to a cited source event for one event in an authorized session.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `session_id` | string | 否 | — | — | Target session id. Omit for the current session. |
| `seq` | integer | 是 | — | — | Target event sequence number. |

输出 schema：有。

## `session_event_read`

Read one full unabridged event and optional neighboring raw-event summaries from an authorized session.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `session_id` | string | 否 | — | — | Target session id. Omit for the current session. |
| `seq` | integer | 是 | — | — | Target event sequence number. |
| `before` | integer | 否 | — | — | Number of preceding raw events to summarize. Omit for none. |
| `after` | integer | 否 | — | — | Number of following raw events to summarize. Omit for none. |

输出 schema：有。

## `web_search`

Search the web for current information. Returns an optional summary answer and a list of source URLs.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `queries` | array | 是 | — | — | 1–4 search queries; their results are merged. |

输出 schema 顶层键：content, sources, truncated。

## `web_fetch`

Fetch the content of a specific HTTP(S) URL and return it decoded to text.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `url` | string | 是 | — | — | The HTTP(S) URL to fetch. |

输出 schema 顶层键：url, statusCode, body, truncated。

## `skill`

Load the full instructions for a skill. Call it before acting on a task that names or clearly matches a skill in the session skill catalog.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `name` | string | 是 | — | — | The exact skill name from the available skills list. |

输出 schema 顶层键：name, provider, resourceBase, content。

## `cordis_inspect_list`

List every Cordis Inspect Provider currently known to the Host, including local Host Providers and the latest manifests synchronized from the Client. Each entry includes its platform, purpose, read-only methods, and input/output schemas. Call this Tool before writing or configuring a plugin, then select the provider and method for cordis_inspect_query from its result. Do not guess names or treat an Inspect method as a business Service that Plugin code can call.

该工具没有输入参数。

输出 schema：有。

## `cordis_inspect_query`

Run a read-only query declared by an Inspect Provider. platform, provider, and method must come from cordis_inspect_list, and input must satisfy that method's schema. Use this Tool before writing plugin code to read exact Service methods, Event modes, plugin Config schemas, Tool schemas, theme tokens, or live Slot trees and props. Host queries run locally. A Client query waits for the first valid page response within the configured timeout; otherwise it reports a Client failure or asks you to reconnect and retry. This Tool cannot invoke business Service methods or modify the runtime.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `platform` | string | 是 | — | host, client | Runtime platform that owns the Provider. |
| `provider` | string | 是 | — | — | Exact Provider ID returned by cordis_inspect_list. |
| `method` | string | 是 | — | — | Exact method name declared by the Provider manifest. |
| `input` | any | 否 | — | — | Optional query input; it must satisfy the method input schema. |

输出 schema：有。

## `terminal_open`

Create a persistent, owner-isolated terminal session from a registered backend type. Use this for shell or REPL state that must survive across tool calls.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `type` | string | 是 | — | — | Registered terminal backend type, usually "shell". |
| `name` | string | 否 | — | — | Optional owner-local display name such as "main" or "gdb". |
| `cwd` | string | 否 | — | — | Initial working directory, relative to the Session current directory when not absolute. |

输出 schema 顶层键：sessionId, name, type, pid, status, motd。

## `terminal_send`

Send text to a persistent terminal. By default Enter is submitted and the call waits for a prompt, stdin wait, output silence, timeout, or session exit. Background mode returns a job id for job_output/job_kill.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `sessionId` | string | 是 | — | — | Terminal session id returned by terminal_open or terminal_list. |
| `text` | string | 是 | — | — | UTF-8 text to write to the terminal. |
| `submit` | boolean | 否 | — | — | Submit Enter after text (default true). Set false for control characters or incomplete REPL input. |
| `run_in_background` | boolean | 否 | — | — | Return a job id immediately; collect with job_output or stop with job_kill. |

输出 schema：有。

## `terminal_read`

Read a bounded page of retained output from a persistent terminal without sending input.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `sessionId` | string | 是 | — | — | Terminal session id. |
| `offset` | number | 否 | — | — | Newest-relative line offset (default 0). |
| `count` | number | 否 | — | — | Requested line count (default 500; backend caps apply). |

输出 schema 顶层键：text, totalLines, lineBegin, lineEnd, truncated。

## `terminal_signal`

Send an allowed signal to the current foreground process group of a persistent terminal.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `sessionId` | string | 是 | — | — | Terminal session id. |
| `signal` | string | 是 | — | SIGINT, SIGTERM, SIGKILL, SIGTSTP, SIGHUP | Signal to deliver. Shell-targeted SIGKILL is rejected; use terminal_close. |

输出 schema 顶层键：delivered, targetPgid。

## `terminal_close`

Close one persistent terminal and wait until its captured owned process tree is gone.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `sessionId` | string | 是 | — | — | Terminal session id. |

输出 schema 顶层键：sessionId, outcome。

## `terminal_list`

List persistent terminal sessions owned by the current agent.

该工具没有输入参数。

输出 schema：有。

## `subagent`

Delegate a self-contained task to a subagent (a separate agent that works in its own context) to offload focused, independent work — research, a scoped implementation, an analysis — so it does not consume this conversation's context. The subagent returns its result, not its intermediate steps. This tool starts an independently managed subagent and immediately returns its id. The runtime notifies you when it finishes. The child reports results with `send_message`; use `send_message` to steer it while running or continue its conversation after it finishes.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `cwd` | string | 否 | — | — | Initial child working directory. Relative paths use your current directory; omitted inherits it. Later directory changes in either agent are independent. |
| `description` | string | 是 | — | — | A short (3-5 word) description of the delegated task, for display. |
| `prompt` | string | 是 | — | — | The complete, self-contained task for the subagent. It does not share this conversation's context, so include everything it needs. |

输出 schema 顶层键：kind, subagentId。

## `subagent_fork`

Delegate a task to a subagent that inherits this conversation: a child agent seeded with all completed turns so far (it does not see the current in-flight turn). Use this when the subtask builds on this conversation's context — a follow-up analysis, a review, a continuation — without consuming this conversation's context for the work itself. You receive its result, not its intermediate steps. This tool starts an independently managed subagent and immediately returns its id. The runtime notifies you when it finishes. The child reports results with `send_message`; use `send_message` to steer it while running or continue its conversation after it finishes.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `cwd` | string | 否 | — | — | Initial child working directory. Relative paths use your current directory; omitted inherits it. Later directory changes in either agent are independent. |
| `description` | string | 是 | — | — | A short (3-5 word) description of the delegated task, for display. |
| `prompt` | string | 是 | — | — | The task for the subagent. It already sees this conversation's completed turns, so build on them freely and state only what is new. |

输出 schema 顶层键：kind, subagentId。

## `send_message`

Send a message to an agent. A working agent receives it at its next step; an idle agent starts a new turn with it. Returns delivery confirmation, not the agent's answer.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `agent_id` | string | 是 | — | — | The agent id of your direct continuable child, or your direct parent when you are a resident continuable child. |
| `message` | string | 是 | — | — | The message to deliver to the agent. |

输出 schema 顶层键：messageId。

## `interrupt_agent`

Ask a subagent to stop its current work. This call returns without waiting for it to stop. You can continue a local direct child's conversation later with send_message. External executions stop permanently and cannot receive follow-ups. Subagents it started will keep running.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `agent_id` | string | 是 | — | — | The id of an agent created under you: your direct child or a deeper descendant. |

输出 schema 顶层键：accepted。

## `list_agents`

List subagents you started, with their ids, labels, and status. running means it is working; inactive means it is not currently working. You will be notified when a subagent finishes; there is no need to keep checking its status. Use send_message to continue the conversation.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `scope` | string | 否 | — | children, descendants | children (default) lists direct children, which accept send_message in any status. descendants lists the whole tree below you with each entry's parent session id and depth; entries deeper than 1 accept only interrupt_agent. |

输出 schema：有。

## `list_subagent_models`

Discover LLM routes for subagents without changing the current Agent. Call with no arguments to list registered providers, with `provider` to list its advertised models, or with `provider` and `model` to inspect that exact model and its reasoning efforts. Catalog membership is advisory: an adapter may accept an unlisted model id. Use the returned ids with a delegation tool's `provider`, `model`, and `reasoning_effort` fields.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `provider` | string | 否 | — | — | Registered LLM provider id. Omit to list providers. |
| `model` | string | 否 | — | — | Exact model id to inspect. Requires provider; omit to list that provider's advertised models. |

输出 schema：有。

## `workflow`

Run a JavaScript workflow script that orchestrates subagents at scale. Use this for work that fans out across many independent pieces — an audit over many files, a migration, multi-angle research, adversarial verification of findings — where you write the orchestration as a script instead of delegating turn by turn.

Script-body hooks:
- `agent(prompt, opts?): Promise<any>` — run one subagent to completion. Without `opts.schema` it resolves to the child's final text; with `opts.schema` (an object-rooted JSON Schema using ONLY type/properties/required/additionalProperties/items/enum/const/oneOf) it resolves to the validated object. Resolves `null` when the child fails (filter with `.filter(Boolean)`). Other opts: `label` (display), `phase` (progress group), and independent `provider`/`model` LLM target overrides.
- `pipeline(items, ...stages): Promise<any[]>` — run each item through the stages independently with NO barrier between stages (prefer this for multi-stage work). Each stage receives `(prev, item, index)`. A stage throw drops that ITEM to `null` and skips its remaining stages.
- `parallel(thunks): Promise<any[]>` — run zero-argument functions concurrently and await ALL of them (a barrier; use only when a stage genuinely needs every prior result together). A throwing thunk resolves to `null`.
- `phase(title)` — start a progress phase; `log(message)` — narrate progress; `args` — the tool call's `args` input, verbatim.

Misused hooks (bad arguments, unknown options, unsupported schemas, tripped caps) end the whole script instead of producing `null`. The script has no filesystem, network, timer, or Node.js APIs; the agents do the work.

| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |
|---|---|---|---|---|---|
| `script` | string | 是 | — | — | The plain JavaScript body, not TypeScript and without an `export const meta` statement; top-level await is allowed. End with `return <value>`; the JSON-serializable value is this tool's result. |
| `meta` | object | 是 | — | — | The workflow identity as plain JSON, not code. |
| `meta.name` | string | 是 | — | — | Short kebab-case workflow name. |
| `meta.description` | string | 是 | — | — | One-line description of what the workflow does. |
| `meta.whenToUse` | string | 否 | — | — | Optional guidance on when this workflow applies. |
| `meta.phases` | array | 否 | — | — | Optional phase declarations matched by phase() calls. |
| `args` | object | 否 | — | — | Optional JSON input exposed to the script as the `args` global (wrap a bare list as a field, e.g. {"files": [...]}). |
| `run_in_background` | boolean | 否 | — | — | Run as a background job: return a job id immediately instead of waiting; the return value arrives with the completion notice. |

输出 schema：有。
