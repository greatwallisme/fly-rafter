#!/usr/bin/env python3
"""Extract the built-in tool schema constants from the dsh tool catalog.

PRD 17 + the builtin-tools contract: every tool's parameter-level schema
is frozen against the deepseek-harness docs/tool-catalog.md and produced
by this script; hand-copying is forbidden. The tool prompt-section texts
(the dsh `ctx.systemPrompt.section` calls) extract from the tool sources
themselves (the 2026-10-29 section-text ruling: they are prompt texts
under the PRD 22 rule and appear in no catalog). The catalog documents
the base registration, so the fr-only registration variants (the
escalation pair, the non-promote timeout text, the pwsh Windows
appendix) stay in the composed sources; everything this script emits is
source-verbatim under the FR_ prefix ruling (PRD 10 judgment: the
managed-variable prefix alone is brand-mapped).

The fs tools' section texts compose conditionally in the dsh sources
(the `tool:write` text appends an edit tail only while `edit` registers),
so the extractor emits the non-empty literal segments in source order and
the consumer composes them with the same rule.

Usage:
    FR_DSH_SOURCE=<dsh checkout> scripts/generate-tool-catalog.py
    FR_DSH_SOURCE=<dsh checkout> scripts/generate-tool-catalog.py --check

Output:
    crates/fr-tools-builtin/src/catalog_gen.rs  extracted constants
"""

import difflib
import json
import os
import re
import subprocess
import sys
import tempfile

REPO_ROOT = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
OUT = os.path.join(REPO_ROOT, "crates", "fr-tools-builtin", "src", "catalog_gen.rs")
OUT_SUBAGENT = os.path.join(REPO_ROOT, "crates", "fr-subagent", "src", "catalog_gen.rs")
# The lsp tool now ships in its own plugin (fr-tool-lsp): the frozen row
# lives beside the tool (the per-plugin catalog judgment).
OUT_LSP = os.path.join(REPO_ROOT, "crates", "fr-tool-lsp", "src", "catalog_gen.rs")
# The create_worktree tool ships in its own plugin (fr-tool-worktree).
OUT_WORKTREE = os.path.join(REPO_ROOT, "crates", "fr-tool-worktree", "src", "catalog_gen.rs")
# The workflow tool ships in its own plugin (fr-tool-workflow).
OUT_WORKFLOW_TOOL = os.path.join(REPO_ROOT, "crates", "fr-tool-workflow", "src", "catalog_gen.rs")

CATALOG = os.path.join("docs", "tool-catalog.md")

# The tool sources carrying the `ctx.systemPrompt.section` calls.
TOOL_SOURCES = {
    "bash": os.path.join("packages", "shell", "tool-bash", "src", "index.ts"),
    "pwsh": os.path.join("packages", "shell", "tool-pwsh", "src", "index.ts"),
    "read": os.path.join("packages", "fs", "tool-fs", "src", "read.ts"),
    "write": os.path.join("packages", "fs", "tool-fs", "src", "write.ts"),
    "edit": os.path.join("packages", "fs", "tool-fs", "src", "edit.ts"),
    "glob": os.path.join("packages", "fs", "tool-fs-search", "src", "glob.ts"),
    "grep": os.path.join("packages", "fs", "tool-fs-search", "src", "grep.ts"),
    "web_search": os.path.join("packages", "web", "tool-web", "src", "search.ts"),
    "web_fetch": os.path.join("packages", "web", "tool-web", "src", "fetch.ts"),
    "lsp": os.path.join("packages", "lsp", "tool-lsp", "src", "index.ts"),
    "workflow": os.path.join("packages", "workflow", "tool-workflow", "src", "index.ts"),
}

# The extracted tools: the Rust constant stem, the parameter-text keys
# each tool's section emits, and the section-text kind (`plain` one-call
# text, `segments` the conditionally composed literals, `none` the
# sources register no section — dsh `str_replace_editor`).
TOOLS = {
    "bash": (
        "BASH",
        [
            ("description", "DESCRIPTION_PROPERTY_TEXT"),
            ("command", "COMMAND_TEXT"),
            ("timeoutMs", "TIMEOUT_MS_PROMOTE_TEXT"),
            ("workdir", "WORKDIR_TEXT"),
            ("run_in_background", "RUN_IN_BACKGROUND_TEXT"),
        ],
        "plain",
    ),
    "pwsh": (
        "PWSH",
        [
            ("description", "DESCRIPTION_PROPERTY_TEXT"),
            ("command", "COMMAND_TEXT"),
            ("timeoutMs", "TIMEOUT_MS_PROMOTE_TEXT"),
            ("workdir", "WORKDIR_TEXT"),
            ("run_in_background", "RUN_IN_BACKGROUND_TEXT"),
        ],
        "plain",
    ),
    "read": (
        "READ",
        [
            ("file_path", "FILE_PATH_TEXT"),
            ("offset", "OFFSET_TEXT"),
            ("limit", "LIMIT_TEXT"),
        ],
        "segments",
    ),
    "write": (
        "WRITE",
        [
            ("file_path", "FILE_PATH_TEXT"),
            ("content", "CONTENT_TEXT"),
        ],
        "segments",
    ),
    "edit": (
        "EDIT",
        [
            ("file_path", "FILE_PATH_TEXT"),
            ("old_string", "OLD_STRING_TEXT"),
            ("new_string", "NEW_STRING_TEXT"),
            ("replace_all", "REPLACE_ALL_TEXT"),
        ],
        "segments",
    ),
    "glob": (
        "GLOB",
        [
            ("pattern", "PATTERN_TEXT"),
            ("path", "PATH_TEXT"),
        ],
        "segments",
    ),
    "grep": (
        "GREP",
        [
            ("pattern", "PATTERN_TEXT"),
            ("path", "PATH_TEXT"),
            ("include", "INCLUDE_TEXT"),
        ],
        "segments",
    ),
    "read_image": (
        "READ_IMAGE",
        [
            ("file_path", "FILE_PATH_TEXT"),
        ],
        "none",
    ),
    "str_replace_editor": (
        "STR_REPLACE_EDITOR",
        [
            ("command", "COMMAND_TEXT"),
            ("path", "PATH_TEXT"),
            ("file_text", "FILE_TEXT_TEXT"),
            ("insert_line", "INSERT_LINE_TEXT"),
            ("new_str", "NEW_STR_TEXT"),
            ("old_str", "OLD_STR_TEXT"),
            ("view_range", "VIEW_RANGE_TEXT"),
        ],
        "none",
    ),
    "skill": (
        "SKILL",
        [
            ("name", "NAME_TEXT"),
        ],
        "none",
    ),
    "todo_write": (
        "TODO_WRITE",
        [
            ("todos", "TODOS_TEXT"),
        ],
        "none",
    ),
    "get_goal": (
        "GET_GOAL",
        [],
        "none",
    ),
    "create_goal": (
        "CREATE_GOAL",
        [
            ("objective", "OBJECTIVE_TEXT"),
            ("max_goal_rounds", "MAX_GOAL_ROUNDS_TEXT"),
        ],
        "none",
    ),
    "update_goal": (
        "UPDATE_GOAL",
        [
            ("goal_id", "GOAL_ID_TEXT"),
            ("revision", "REVISION_TEXT"),
            ("action", "ACTION_TEXT"),
            ("objective", "OBJECTIVE_TEXT"),
            ("max_goal_rounds", "MAX_GOAL_ROUNDS_TEXT"),
            ("blocked_reason", "BLOCKED_REASON_TEXT"),
        ],
        "none",
    ),
    "job_kill": (
        "JOB_KILL",
        [
            ("job_id", "JOB_ID_TEXT"),
            ("reason", "REASON_TEXT"),
        ],
        "none",
    ),
    "job_list": (
        "JOB_LIST",
        [],
        "none",
    ),
    "job_output": (
        "JOB_OUTPUT",
        [
            ("job_id", "JOB_ID_TEXT"),
            ("wait", "WAIT_TEXT"),
            ("timeout_ms", "TIMEOUT_MS_TEXT"),
        ],
        "none",
    ),
    "schedule_create": (
        "SCHEDULE_CREATE",
        [],
        "none",
    ),
    "schedule_delete": (
        "SCHEDULE_DELETE",
        [],
        "none",
    ),
    "schedule_list": (
        "SCHEDULE_LIST",
        [],
        "none",
    ),
    "schedule_update": (
        "SCHEDULE_UPDATE",
        [],
        "none",
    ),
    "ask_user_question": (
        "ASK_USER_QUESTION",
        [
            ("questions", "QUESTIONS_TEXT"),
        ],
        "none",
    ),
    "exit_plan_mode": (
        "EXIT_PLAN_MODE",
        [
            ("plan", "PLAN_TEXT"),
        ],
        "none",
    ),
    "session_event_read": (
        "SESSION_EVENT_READ",
        [
            ("session_id", "SESSION_ID_TEXT"),
            ("seq", "SEQ_TEXT"),
            ("before", "BEFORE_TEXT"),
            ("after", "AFTER_TEXT"),
        ],
        "none",
    ),
    "session_event_search": (
        "SESSION_EVENT_SEARCH",
        [
            ("session_id", "SESSION_ID_TEXT"),
            ("query", "QUERY_TEXT"),
            ("seq_from", "SEQ_FROM_TEXT"),
            ("seq_to", "SEQ_TO_TEXT"),
            ("time_from", "TIME_FROM_TEXT"),
            ("time_to", "TIME_TO_TEXT"),
            ("event_types", "EVENT_TYPES_TEXT"),
            ("surfaces", "SURFACES_TEXT"),
        ],
        "none",
    ),
    "session_event_trace": (
        "SESSION_EVENT_TRACE",
        [
            ("session_id", "SESSION_ID_TEXT"),
            ("seq", "SEQ_TEXT"),
        ],
        "none",
    ),
    "session_search": (
        "SESSION_SEARCH",
        [
            ("query", "QUERY_TEXT"),
            ("session_ids", "SESSION_IDS_TEXT"),
            ("created_at_from", "CREATED_AT_FROM_TEXT"),
            ("created_at_to", "CREATED_AT_TO_TEXT"),
            ("parent_session_ids", "PARENT_SESSION_IDS_TEXT"),
            ("include_root_sessions", "INCLUDE_ROOT_SESSIONS_TEXT"),
            ("availability", "AVAILABILITY_TEXT"),
            ("event_seq_from", "EVENT_SEQ_FROM_TEXT"),
            ("event_seq_to", "EVENT_SEQ_TO_TEXT"),
            ("event_time_from", "EVENT_TIME_FROM_TEXT"),
            ("event_time_to", "EVENT_TIME_TO_TEXT"),
            ("event_types", "EVENT_TYPES_TEXT"),
            ("event_surfaces", "EVENT_SURFACES_TEXT"),
        ],
        "none",
    ),
    "session_trace": (
        "SESSION_TRACE",
        [
            ("session_id", "SESSION_ID_TEXT"),
        ],
        "none",
    ),
    "terminal_open": (
        "TERMINAL_OPEN",
        [],
        "none",
    ),
    "terminal_send": (
        "TERMINAL_SEND",
        [],
        "none",
    ),
    "terminal_read": (
        "TERMINAL_READ",
        [],
        "none",
    ),
    "terminal_signal": (
        "TERMINAL_SIGNAL",
        [],
        "none",
    ),
    "terminal_close": (
        "TERMINAL_CLOSE",
        [],
        "none",
    ),
    "terminal_list": (
        "TERMINAL_LIST",
        [],
        "none",
    ),
    "web_search": (
        "WEB_SEARCH",
        [
            ("queries", "QUERIES_TEXT"),
        ],
        "segments",
    ),
    "web_fetch": (
        "WEB_FETCH",
        [
            ("url", "URL_TEXT"),
        ],
        "segments",
    ),
    "working_directory": (
        "WORKING_DIRECTORY",
        [
            ("cd", "CD_TEXT"),
        ],
        "none",
    ),
    "cordis_inspect_list": (
        "CORDIS_INSPECT_LIST",
        [],
        "none",
    ),
    "cordis_inspect_query": (
        "CORDIS_INSPECT_QUERY",
        [
            ("platform", "PLATFORM_TEXT"),
            ("provider", "PROVIDER_TEXT"),
            ("method", "METHOD_TEXT"),
            ("input", "INPUT_TEXT"),
        ],
        "none",
    ),
    "lsp": (
        "LSP",
        [
            ("operation", "OPERATION_TEXT"),
            ("file_path", "FILE_PATH_TEXT"),
            ("line", "LINE_TEXT"),
            ("character", "CHARACTER_TEXT"),
        ],
        "lsp",
    ),
    "load_workspace_dependencies": (
        "LOAD_WORKSPACE_DEPENDENCIES",
        [],
        "none",
    ),
    "plugin_manager": (
        "PLUGIN_MANAGER",
        [],
        "none",
    ),
    # The deliverables declaration tool (PRD 19.2 entry 60: the 19.1 present
    # exclusion is lifted for M5 web, where the deliverables card consumes
    # the `deliverables/presented` event this tool appends).
    "present": (
        "PRESENT",
        [],
        "none",
    ),
    # The workflow orchestration tool (PRD 19.2 entry 134: workflow moved out
    # of the 19.1 exclusion).
    "workflow": (
        "WORKFLOW",
        [
            ("script", "SCRIPT_TEXT"),
            ("meta", "META_TEXT"),
            ("args", "ARGS_TEXT"),
            ("run_in_background", "RUN_IN_BACKGROUND_TEXT"),
        ],
        "workflow",
    ),
    # The worktree creation tool (PRD 19.2 entry 134: create-worktree moved
    # out of the 19.1 exclusion with the experimental worktree pair).
    "create_worktree": (
        "CREATE_WORKTREE",
        [
            ("name", "NAME_TEXT"),
            ("from", "FROM_TEXT"),
        ],
        "none",
    ),
}

# The persistent-shell pair reuses the `bash`/`pwsh` tool names inside
# their own package sections, so their anchors are scoped under the
# package header (the plain `### bash` anchor finds tool-bash first).
SCOPED_TOOLS = {
    ("@deepseek-ai/dsh-tool-bash-persistent", "bash"): "BASH_PERSISTENT",
    ("@deepseek-ai/dsh-tool-pwsh-persistent", "pwsh"): "PWSH_PERSISTENT",
}

# The subagent five-tool family (fr-subagent owns the definitions; Q2A):
# the package scoping skips the excluded experimental agent-team duplicates.
SUBAGENT_TOOLS = {
    "subagent": ("SUBAGENT", "@deepseek-ai/dsh-tool-subagent"),
    "list_subagent_models": ("LIST_SUBAGENT_MODELS", "@deepseek-ai/dsh-tool-subagent"),
    "interrupt_agent": ("INTERRUPT_AGENT", "@deepseek-ai/dsh-tool-subagent-control"),
    "list_agents": ("LIST_AGENTS", "@deepseek-ai/dsh-tool-subagent-control"),
    "send_message": ("SEND_MESSAGE", "@deepseek-ai/dsh-tool-subagent-control"),
}

HEADER = """\
//! Generated shell-tool catalog constants; do not edit.
//!
//! @generated by scripts/generate-tool-catalog.py from the deepseek-harness
//! docs/tool-catalog.md (FR_DSH_SOURCE). DO NOT EDIT: rerun
//! `FR_DSH_SOURCE=<dsh checkout> scripts/generate-tool-catalog.py`.
//! Brand-mapped for fr: the managed-variable prefix ($DSH_ -> $FR_) and the
//! product noun (DSH -> FR, `engines.dsh` -> `engines.fr`) so fr-own model
//! text carries no upstream name; every other byte is catalog-verbatim.

#![allow(
    clippy::doc_markdown,
    reason = "generated provenance comments quote catalog paths verbatim"
)]"""


SUBAGENT_HEADER = (
    "//! Generated subagent tool catalog constants; do not edit.\n"
    "//!\n"
    "//! @generated by scripts/generate-tool-catalog.py from the deepseek-harness\n"
    "//! docs/tool-catalog.md and the tool-subagent section source (FR_DSH_SOURCE).\n"
    "//! DO NOT EDIT: rerun `FR_DSH_SOURCE=<dsh checkout> scripts/generate-tool-catalog.py`.\n"
    "//! Brand-mapped for fr: the managed-variable prefix ($DSH_ -> $FR_) and\n"
    "//! the product noun (DSH -> FR) so fr-own model text carries no upstream\n"
    "//! name; every other byte is catalog-verbatim.\n"
    "\n"
    "#![allow(\n"
    "    clippy::doc_markdown,\n"
    "    reason = \"generated provenance comments quote catalog paths verbatim\"\n"
    ")]"
)
class ExtractError(Exception):
    """One catalog anchor failed to resolve against the sources."""


def raw_literal(text):
    """Renders one text as a raw Rust string literal.

    A raw string closes at the sequence `"` + hashes (backslashes are
    literal there), so the delimiter grows until the text can no longer
    close it.
    """
    hashes = ""
    while f'"{hashes}' in text:
        hashes += "#"
    return f'r{hashes}"{text}"{hashes}'


def read_catalog(source_root):
    with open(os.path.join(source_root, CATALOG), encoding="utf-8") as handle:
        return handle.read()


def extract_tool(text, tool):
    """Extracts one tool's description paragraph and parameters JSON."""
    anchor = re.search(rf"^### `{tool}`$", text, re.M)
    if anchor is None:
        raise ExtractError(f"catalog has no `### `{tool}`` section")
    body = text[anchor.end():]
    next_heading = re.search(r"^#{2,3} `", body[1:], re.M)
    if next_heading is not None:
        body = body[: 1 + next_heading.start()]
    fence = body.split("```json", 1)
    if len(fence) != 2:
        raise ExtractError(f"catalog section `{tool}` carries no json fence")
    description = fence[0].strip()
    json_text = fence[1].split("```", 1)[0].strip()
    try:
        parsed = json.loads(json_text)
    except json.JSONDecodeError as error:
        raise ExtractError(f"catalog section `{tool}` json fence: {error}") from error
    return description, json_text, parsed


def extract_tool_scoped(text, package, tool):
    """Extracts one tool's description and parameters inside one package
    section (the persistent pair reuses the `bash`/`pwsh` names)."""
    package_anchor = re.search(rf"^## `{package}`$", text, re.M)
    if package_anchor is None:
        raise ExtractError(f"catalog has no `## `{package}`` section")
    body = text[package_anchor.end():]
    next_package = re.search(r"^## `", body[1:], re.M)
    if next_package is not None:
        body = body[: 1 + next_package.start()]
    return extract_tool(body, tool)


def ts_unescape(segment):
    """Unescapes one TS single-quoted literal body (fail-closed)."""
    out = []
    index = 0
    while index < len(segment):
        char = segment[index]
        if char != "\\":
            out.append(char)
            index += 1
            continue
        index += 1
        if index >= len(segment):
            raise ExtractError("dangling backslash in a section text literal")
        escape = segment[index]
        mapped = {"'": "'", "\\": "\\", "n": "\n", "t": "\t"}.get(escape)
        if mapped is None:
            raise ExtractError(f"unsupported escape \\{escape} in a section text literal")
        out.append(mapped)
        index += 1
    return "".join(out)


def extract_plan_mode_section(source_root):
    """Extracts the plan-mode deployment guidance (the dsh-base
    `cordis.patch.yml` plan-mode row's `config.section` YAML block scalar,
    dedented per YAML block-clip rules; brand mapping runs after)."""
    with open(os.path.join(source_root, "packages", "bundle", "base", "cordis.patch.yml"), encoding="utf-8") as handle:
        lines = handle.read().split("\n")
    anchor = next(i for i, line in enumerate(lines) if line.strip() == "- id: plan-mode")
    section_line = next(i for i in range(anchor, len(lines)) if lines[i].strip() == "section: |")
    # The block scalar runs until the first non-blank line at or below the
    # `section:` indent; blank lines inside stay content (YAML block-clip).
    section_indent = len(lines[section_line]) - len(lines[section_line].lstrip(" "))
    content = []
    for line in lines[section_line + 1:]:
        if line.strip() == "":
            content.append("")
            continue
        indent = len(line) - len(line.lstrip(" "))
        if indent <= section_indent:
            break
        content.append(line)
    nonempty = [line for line in content if line != ""]
    if not nonempty:
        raise ExtractError("the plan-mode patch row carries no section block")
    dedent = min(len(line) - len(line.lstrip(" ")) for line in nonempty)
    return "\n".join(line[dedent:] if line else "" for line in content[:-1])


def extract_section_text(source, tool):
    """Extracts one tool's prompt-section text (the dsh
    `ctx.systemPrompt.section` call; a multi-segment `'a' + 'b'`
    concatenation joins into one text)."""
    anchor = source.find(f"name: 'tool:{tool}'")
    if anchor < 0:
        raise ExtractError(f"tool source carries no section for `tool:{tool}`")
    call_end = source.find("})", anchor)
    if call_end < 0:
        raise ExtractError(f"the `tool:{tool}` section call never closes")
    body = source[anchor:call_end]
    marker = body.find("text:")
    if marker < 0:
        raise ExtractError(f"the `tool:{tool}` section call carries no text")
    expression = body[marker + len("text:"):]
    segments = re.findall(r"'((?:[^'\\]|\\.)*)'", expression)
    if not segments:
        raise ExtractError(f"the `tool:{tool}` section text parses no literals")
    return "".join(ts_unescape(segment) for segment in segments)


def extract_section_text_segments(source, tool):
    """Extracts one tool's prompt-section text as its non-empty literal
    segments (the dsh section texts that compose conditionally: the
    `ctx.tools.get(...)` probes strip out first, then the remaining
    string literals join in source order, empty ternary arms dropped)."""
    anchor = source.find(f"name: 'tool:{tool}'")
    if anchor < 0:
        raise ExtractError(f"tool source carries no section for `tool:{tool}`")
    call_end = source.find("\n  })", anchor)
    if call_end < 0:
        close = source.find("})", anchor)
        if close < 0:
            raise ExtractError(f"the `tool:{tool}` section call never closes")
        call_end = close
    body = source[anchor:call_end]
    marker = body.find("text:")
    if marker < 0:
        raise ExtractError(f"the `tool:{tool}` section call carries no text")
    expression = body[marker + len("text:"):]
    stripped = re.sub(r"ctx\.tools\.get\('[^']+', scope\)", "", expression)
    literals = re.findall(r"'((?:[^'\\]|\\.)*)'", stripped)
    segments = [ts_unescape(segment) for segment in literals]
    kept = [segment for segment in segments if segment]
    if not kept:
        raise ExtractError(f"the `tool:{tool}` section text parses no literals")
    return kept


def extract_lsp_section_text(source):
    """Extracts the `tool:lsp` section text (the dsh `LSP_PROMPT_TEXT`
    constant: a single-quoted literal whose assignment sits inside its
    blank-line-delimited statement block)."""
    anchor = source.find("export const LSP_PROMPT_TEXT")
    if anchor < 0:
        raise ExtractError("tool-lsp source carries no LSP_PROMPT_TEXT")
    end = source.find("\n\n", anchor)
    statements = source[anchor:end if end > 0 else len(source)]
    literals = re.findall(r"'((?:[^'\\]|\\.)*)'", statements)
    if not literals:
        raise ExtractError("LSP_PROMPT_TEXT parses no literals")
    return "".join(ts_unescape(segment) for segment in literals)


def extract_workflow_section_template(source):
    """Extracts the `tool:${toolName}` section template's head and tail
    around the `${toolName}` interpolation (dsh tool-workflow source)."""
    anchor = source.find("name: `tool:${toolName}`")
    if anchor < 0:
        raise ExtractError("tool-workflow source carries no tool-name section")
    text_anchor = source.find("text:", anchor)
    if text_anchor < 0:
        raise ExtractError("tool-workflow section carries no text")
    start = source.find("`", text_anchor)
    end = source.find("`", start + 1)
    if start < 0 or end < 0:
        raise ExtractError("tool-workflow section template never opens or closes")
    template = source[start + 1:end]
    marker = "${toolName}"
    if marker not in template:
        raise ExtractError("tool-workflow section template carries no ${toolName}")
    head, tail = template.split(marker, 1)
    return head, tail


def extract_working_directory_output_texts(source):
    """Extracts the `working_directory` output schema's cwd row text (the
    dsh tool source's output.schema.properties.cwd.description; the
    catalog carries the parameters block only)."""
    anchor = source.find("cwd: {")
    if anchor < 0:
        raise ExtractError("tool-working-directory source carries no cwd output row")
    end = source.find("}", anchor)
    row = source[anchor:end]
    marker = row.find("description:")
    if marker < 0:
        raise ExtractError("the cwd output row carries no description")
    literals = re.findall(r"'((?:[^'\\]|\\.)*)'", row[marker + len("description:"):])
    if len(literals) != 1:
        raise ExtractError(f"the cwd description parses {len(literals)} literals, expected 1")
    return ts_unescape(literals[0])


def extract_todo_description_segments(source):
    """Extracts the todo description's four dsh constants (HEAD, PARALLEL,
    SINGLE, TAIL): each is a single-quoted-literal concatenation whose
    statement body sits inside its blank-line-delimited statement block."""
    segments = {}
    for name in ("HEAD", "PARALLEL", "SINGLE", "TAIL"):
        anchor = source.find(f"const DESCRIPTION_{name}")
        if anchor < 0:
            raise ExtractError(f"todo source carries no DESCRIPTION_{name}")
        end = source.find("\n\n", anchor)
        statements = source[anchor:end if end > 0 else len(source)]
        literals = re.findall(r"'((?:[^'\\]|\\.)*)'", statements)
        if not literals:
            raise ExtractError(f"DESCRIPTION_{name} parses no literals")
        segments[name] = "".join(ts_unescape(segment) for segment in literals)
    return segments


def extract_goal_section_segments(source):
    """Extracts the `tool:goal` section text around its one interpolation
    (the dsh `guidance(threshold)` template literal): the single-quoted
    literals before `${blockedAfter}` join with the template's own head
    fragment into HEAD, and the template's tail fragment with the
    following literals into TAIL; the consumer composes
    HEAD + threshold + TAIL."""
    anchor = source.find("function guidance")
    if anchor < 0:
        raise ExtractError("tool-goal source carries no guidance function")
    end = source.find("\n}", anchor)
    if end < 0:
        raise ExtractError("the guidance function never closes")
    body = source[anchor:end]
    marker = body.find("return")
    if marker < 0:
        raise ExtractError("the guidance function carries no return")
    expression = body[marker + len("return"):]

    placeholder = "${blockedAfter}"
    if placeholder not in expression:
        raise ExtractError("the guidance template carries no ${blockedAfter}")
    before, after = expression.split(placeholder, 1)
    head_literals = "".join(ts_unescape(s) for s in re.findall(r"'((?:[^'\\]|\\.)*)'", before))
    template_head = re.search(r"`([^`]*)$", before)
    if template_head is None:
        raise ExtractError("the guidance template head never opens")
    head = head_literals + template_head.group(1)
    template_tail = re.search(r"^([^`]*)`", after)
    if template_tail is None:
        raise ExtractError("the guidance template tail never closes")
    tail_literals = "".join(ts_unescape(s) for s in re.findall(r"'((?:[^'\\]|\\.)*)'", after))
    tail = template_tail.group(1) + tail_literals
    return head, tail


def extract_session_query_section_text(source):
    """Extracts the shared `tool:session-query` section text (the dsh
    `PROMPT_TEXT` constant: a single-quoted-literal concatenation whose
    statement body sits inside its blank-line-delimited statement block;
    one section serves the five session-query tools)."""
    anchor = source.find("const PROMPT_TEXT")
    if anchor < 0:
        raise ExtractError("tool-session-query source carries no PROMPT_TEXT")
    end = source.find("\n\n", anchor)
    statements = source[anchor:end if end > 0 else len(source)]
    literals = re.findall(r"'((?:[^'\\]|\\.)*)'", statements)
    if not literals:
        raise ExtractError("PROMPT_TEXT parses no literals")
    return "".join(ts_unescape(segment) for segment in literals)


def extract_overcap_variants(source):
    """Extracts the glob description's over-cap behavior phrases (the dsh
    `overCapDescription` ternary): the sampled phrase and the
    modification-time-head phrase, in ternary order."""
    anchor = source.find("const overCapDescription = caps.sampleOverCapGlobResults")
    if anchor < 0:
        raise ExtractError("glob source carries no overCapDescription ternary")
    line_end = source.find("\n", anchor)
    line = source[anchor:line_end if line_end > 0 else len(source)]
    literals = re.findall(r"'((?:[^'\\]|\\.)*)'", line)
    if len(literals) != 2:
        raise ExtractError(
            f"the overCapDescription ternary parses {len(literals)} literals, expected 2"
        )
    return literals[0], literals[1]


def extract_subagent_section(source):
    """Extracts the `tool:${toolName}` section template's head and tail
    around the visible-names interpolation."""
    anchor = source.find("Start independent delegations with")
    if anchor < 0:
        raise ExtractError("tool-subagent source carries no delegation section text")
    start = source.rfind("`", 0, anchor)
    end = source.find("`", anchor)
    if start < 0 or end < 0:
        raise ExtractError("the delegation section template never opens or closes")
    template = source[start + 1:end]
    marker = "${names}"
    if marker not in template:
        raise ExtractError("the delegation section template carries no ${names}")
    head, tail = template.split(marker, 1)
    return head, tail


def extract_subagent_delegation_context(source):
    """Extracts the `SUBAGENT_DELEGATION_CONTEXT` statement: the dsh
    child-agent runtime-context text, written as a `+`-joined chain of
    single-quoted literals.

    The anchor is line-anchored (`^export const NAME` with a statement
    end) so a prefix sibling such as `SUBAGENT_DELEGATION_CONTEXT_UNUSED`
    can never be matched, and every `+`-joined term must be a literal:
    an identifier or call spliced into the chain refuses instead of being
    silently deleted from the emitted text.
    """
    # The chain splitter below looks for `'\n`; a CRLF checkout must read
    # the same statements rather than fail as "never terminates".
    source = source.replace("\r\n", "\n")
    anchor = re.search(r"^export const SUBAGENT_DELEGATION_CONTEXT(?=[\s=:])", source, re.M)
    if anchor is None:
        raise ExtractError("child-agent source carries no SUBAGENT_DELEGATION_CONTEXT")
    equals = source.find("=", anchor.end())
    if equals < 0:
        raise ExtractError("SUBAGENT_DELEGATION_CONTEXT has no initializer")
    # The chain runs to the first line whose literal ends the statement
    # (the following trimmed line does not continue with `+`).
    end = source.find("'\n", equals)
    while end >= 0 and source[end + 2:].lstrip().startswith("+"):
        end = source.find("'\n", end + 2)
    if end < 0:
        raise ExtractError("SUBAGENT_DELEGATION_CONTEXT never terminates")
    chain = source[equals + 1:end + 2]
    # Term-by-term: each `+`-joined term must be exactly one literal, so a
    # non-literal segment cannot be dropped without failing here.
    terms = [term.strip() for term in re.split(r"\+", chain)]
    literals = []
    for term in terms:
        if not term:
            continue
        match = re.fullmatch(r"'((?:[^'\\]|\\.)*)'", term)
        if match is None:
            raise ExtractError(
                f"SUBAGENT_DELEGATION_CONTEXT term {term[:40]!r} is not a plain string literal"
            )
        literals.append(ts_unescape(match.group(1)))
    if not literals:
        raise ExtractError("SUBAGENT_DELEGATION_CONTEXT parses no literals")
    return "".join(literals)


def brand_map(text):
    """The fr brand rulings applied to model-visible catalog text.

    The managed-variable prefix maps (`$env:DSH_`/`DSH_` -> FR_). The product
    noun also maps so fr-own prose does not carry dsh's name: a standalone
    `DSH` becomes `FR` (the user's 2026-11-29 ruling — 1:1 is behaviour, not
    copying the upstream product name into fr's own text), and the manifest
    field `engines.dsh` becomes `engines.fr` to match what fr reads.
    """
    mapped = text.replace("$env:DSH_", "$env:FR_").replace("DSH_", "FR_")
    mapped = mapped.replace("engines.dsh", "engines.fr")
    # The standalone product noun: `DSH` not part of an identifier (already
    # handled env prefixes) and not the `engines.` key above.
    return mapped.replace("DSH ", "FR ").replace("DSH.", "FR.").replace("DSH,", "FR,")


def parameter_text(parsed, key):
    """One property's catalog description text."""
    properties = parsed.get("properties", {})
    if key not in properties:
        raise ExtractError(f"catalog parameters carry no `{key}` property")
    description = properties[key].get("description")
    if not isinstance(description, str):
        raise ExtractError(f"catalog property `{key}` carries no description text")
    return description


def emit():
    source_root = os.environ.get("FR_DSH_SOURCE")
    if not source_root:
        print(
            "generate-tool-catalog: set FR_DSH_SOURCE to the deepseek-harness "
            "checkout (the catalog constants extract against the sources)",
            file=sys.stderr,
        )
        return 1
    catalog = read_catalog(source_root)
    blocks = [HEADER]
    lsp_blocks = [
        HEADER,
        "\n// The lsp tool's frozen catalog rows (dsh tool-lsp; the plugin owns\n"
        "// its extraction face).\n",
    ]
    worktree_blocks = [
        HEADER,
        "\n// The create_worktree tool's frozen catalog rows (dsh\n"
        "// experimental-tool-worktree; the plugin owns its extraction face).\n",
    ]
    workflow_blocks = [
        HEADER,
        "\n// The workflow tool's frozen catalog rows (dsh tool-workflow; the\n"
        "// plugin owns its extraction face).\n",
    ]
    extracted = {}
    for tool, (stem, keys, section_kind) in TOOLS.items():
        # The lsp row moved to its own plugin crate: its constants ride the
        # separate output file instead of the builtin catalog.
        if tool == "lsp":
            out = lsp_blocks
        elif tool == "create_worktree":
            out = worktree_blocks
        elif tool == "workflow":
            out = workflow_blocks
        else:
            out = blocks
        description, _, parsed = extract_tool(catalog, tool)
        description = brand_map(description)
        parameters = brand_map(json.dumps(parsed, indent=2, ensure_ascii=False))
        extracted[tool] = (description, parameters, parsed)
        out.append(f"\n/// The `{tool}` tool description (catalog-verbatim).\n")
        out.append(f"pub const {stem}_DESCRIPTION: &str = {raw_literal(description)};\n")
        out.append(
            f"\n/// The `{tool}` parameter table (the json block, verbatim).\n"
        )
        out.append(
            f"pub const {stem}_PARAMETERS_JSON: &str = {raw_literal(parameters)};\n"
        )
        if section_kind != "none":
            source_root_tool = os.path.join(source_root, TOOL_SOURCES[tool])
            with open(source_root_tool, encoding="utf-8") as handle:
                source = handle.read()
            if section_kind == "workflow":
                head, tail = extract_workflow_section_template(source)
                out.append(
                    "\n/// The `tool:workflow` prompt-section text before the tool-name"
                    " interpolation (source-verbatim).\n"
                )
                out.append(
                    f"pub const {stem}_SECTION_TEXT_HEAD: &str = {raw_literal(brand_map(head))};\n"
                )
                out.append(
                    "\n/// The `tool:workflow` prompt-section text after the tool-name"
                    " interpolation (source-verbatim).\n"
                )
                out.append(
                    f"pub const {stem}_SECTION_TEXT_TAIL: &str = {raw_literal(brand_map(tail))};\n"
                )
            elif section_kind == "lsp":
                section_text = brand_map(extract_lsp_section_text(source))
                out.append(
                    f"\n/// The `tool:{tool}` prompt-section text (the dsh"
                    f" `LSP_PROMPT_TEXT` constant, source-verbatim).\n"
                )
                out.append(
                    f"pub const {stem}_SECTION_TEXT: &str = {raw_literal(section_text)};\n"
                )
            elif section_kind == "plain":
                section_text = brand_map(extract_section_text(source, tool))
                out.append(
                    f"\n/// The `tool:{tool}` prompt-section text (the dsh"
                    f" `ctx.systemPrompt.section` call, source-verbatim).\n"
                )
                out.append(
                    f"pub const {stem}_SECTION_TEXT: &str = {raw_literal(section_text)};\n"
                )
            else:
                segments = [brand_map(s) for s in extract_section_text_segments(source, tool)]
                if len(segments) == 1:
                    out.append(
                        f"\n/// The `tool:{tool}` prompt-section text (the dsh"
                        f" `ctx.systemPrompt.section` call, source-verbatim).\n"
                    )
                    out.append(
                        f"pub const {stem}_SECTION_TEXT: &str = {raw_literal(segments[0])};\n"
                    )
                else:
                    rendered = ", ".join(raw_literal(segment) for segment in segments)
                    out.append(
                        f"\n/// The `tool:{tool}` prompt-section text segments (the dsh"
                        f" `ctx.systemPrompt.section` call, source-verbatim; the consumer"
                        f" composes them with the source's conditional rule).\n"
                    )
                    out.append(
                        f"pub const {stem}_SECTION_TEXTS: [&str; {len(segments)}] = [{rendered}];\n"
                    )
        if tool == "glob":
            source_root_tool = os.path.join(source_root, TOOL_SOURCES["glob"])
            with open(source_root_tool, encoding="utf-8") as handle:
                source = handle.read()
            sampled, head = extract_overcap_variants(source)
            blocks.append(
                "\n/// The sampled over-cap phrase of the `glob` description (the dsh"
                " `overCapDescription` ternary's true arm, source-verbatim; the composed"
                " registration swaps by the baked sampling switch).\n"
            )
            blocks.append(
                f"pub const GLOB_OVERCAP_SAMPLED_TEXT: &str = {raw_literal(sampled)};\n"
            )
            blocks.append(
                "\n/// The head over-cap phrase of the `glob` description (the dsh"
                " `overCapDescription` ternary's false arm, source-verbatim).\n"
            )
            blocks.append(
                f"pub const GLOB_OVERCAP_HEAD_TEXT: &str = {raw_literal(head)};\n"
            )
        if tool == "todo_write":
            with open(os.path.join(source_root, "packages", "todo", "tool-todo", "src", "index.ts"), encoding="utf-8") as handle:
                source = handle.read()
            segments = extract_todo_description_segments(source)
            labels = {
                "HEAD": "head segment (the policy-stable prefix, source-verbatim; the composed description prepends it to the active-status clause)",
                "PARALLEL": "middle segment (the dsh `DESCRIPTION_PARALLEL` constant, source-verbatim; the parallel variant's active-status clause)",
                "SINGLE": "middle segment (the dsh `DESCRIPTION_SINGLE` constant, source-verbatim; the single-active variant's active-status clause)",
                "TAIL": "tail segment (the policy-stable suffix, source-verbatim)",
            }
            for name in ("HEAD", "PARALLEL", "SINGLE", "TAIL"):
                blocks.append(
                    f"\n/// The `todo_write` description {labels[name]}.\n"
                )
                blocks.append(
                    f"pub const TODO_WRITE_DESCRIPTION_{name}: &str = {raw_literal(brand_map(segments[name]))};\n"
                )
        if tool == "create_goal":
            with open(os.path.join(source_root, "packages", "goal", "tool-goal", "src", "index.ts"), encoding="utf-8") as handle:
                source = handle.read()
            head, tail = extract_goal_section_segments(source)
            blocks.append(
                "\n/// The `tool:goal` prompt-section text before the blocked threshold (the dsh"
                " `guidance()` template's pre-interpolation segments, source-verbatim; the consumer"
                " composes HEAD + threshold + TAIL).\n"
            )
            blocks.append(
                f"pub const GOAL_SECTION_TEXT_HEAD: &str = {raw_literal(brand_map(head))};\n"
            )
            blocks.append(
                "\n/// The `tool:goal` prompt-section text after the blocked threshold (the dsh"
                " `guidance()` template's post-interpolation segments, source-verbatim).\n"
            )
            blocks.append(
                f"pub const GOAL_SECTION_TEXT_TAIL: &str = {raw_literal(brand_map(tail))};\n"
            )
        if tool == "terminal_list":
            with open(
                os.path.join(source_root, "packages", "experimental", "tool-terminal", "src", "index.ts"),
                encoding="utf-8",
            ) as handle:
                source = handle.read()
            section_text = brand_map(extract_section_text(source, "pty"))
            blocks.append(
                "\n/// The `tool:pty` prompt-section text (the dsh `ctx.systemPrompt.section`"
                " call in the tool-terminal plugin's apply, source-verbatim; one section"
                " serves the six terminal tools).\n"
            )
            blocks.append(
                f"pub const PTY_SECTION_TEXT: &str = {raw_literal(section_text)};\n"
            )
        if tool == "job_output":
            with open(os.path.join(source_root, "packages", "jobs", "tool-jobs", "src", "index.ts"), encoding="utf-8") as handle:
                source = handle.read()
            section_text = brand_map(extract_section_text(source, "jobs"))
            blocks.append(
                "\n/// The `tool:jobs` prompt-section text (the dsh `ctx.systemPrompt.section`"
                " call in the tool-jobs plugin's apply, source-verbatim; one section serves"
                " the three job controls).\n"
            )
            blocks.append(
                f"pub const JOBS_SECTION_TEXT: &str = {raw_literal(section_text)};\n"
            )
        if tool == "working_directory":
            with open(os.path.join(source_root, "packages", "session", "tool-working-directory", "src", "index.ts"), encoding="utf-8") as handle:
                source = handle.read()
            cwd_text = extract_working_directory_output_texts(source)
            blocks.append(
                "\n/// The `working_directory` output schema's cwd row text (the dsh tool"
                " source's output.schema.properties.cwd.description, source-verbatim; the"
                " catalog carries the parameters block only).\n"
            )
            blocks.append(
                f"pub const WORKING_DIRECTORY_CWD_TEXT: &str = {raw_literal(cwd_text)};\n"
            )
        if tool == "exit_plan_mode":
            blocks.append(
                "\n/// The `plan:policy` prompt-section text (the dsh-base deployment"
                " config in packages/bundle/base/cordis.patch.yml, source-verbatim;"
                " the plan-mode service renders it while plan mode is active or"
                " pending).\n"
            )
            blocks.append(
                f"pub const PLAN_MODE_SECTION_TEXT: &str = "
                f"{raw_literal(brand_map(extract_plan_mode_section(source_root)))};\n"
            )
        if tool == "session_search":
            with open(
                os.path.join(source_root, "packages", "experimental", "tool-session-query", "src", "index.ts"),
                encoding="utf-8",
            ) as handle:
                source = handle.read()
            section_text = brand_map(extract_session_query_section_text(source))
            blocks.append(
                "\n/// The `tool:session-query` prompt-section text (the dsh `PROMPT_TEXT`"
                " constant in the tool-session-query plugin's source, source-verbatim;"
                " one section serves the five session-query tools).\n"
            )
            blocks.append(
                f"pub const SESSION_QUERY_SECTION_TEXT: &str = {raw_literal(section_text)};\n"
            )
        for key, suffix in keys:
            text = brand_map(parameter_text(parsed, key))
            out.append(
                f"\n/// The `{tool}` `{key}` parameter description (catalog-verbatim).\n"
            )
            out.append(
                f"pub const {stem}_{suffix}: &str = {raw_literal(text)};\n"
            )
    for (package, tool), stem in SCOPED_TOOLS.items():
        description, _, parsed = extract_tool_scoped(catalog, package, tool)
        description = brand_map(description)
        parameters = brand_map(json.dumps(parsed, indent=2, ensure_ascii=False))
        blocks.append(
            f"\n/// The persistent `{tool}` tool description (catalog-verbatim; the"
            f" dsh `{package}` package section).\n"
        )
        blocks.append(
            f"pub const {stem}_DESCRIPTION: &str = {raw_literal(description)};\n"
        )
        blocks.append(
            f"\n/// The persistent `{tool}` parameter table (the json block, verbatim).\n"
        )
        blocks.append(
            f"pub const {stem}_PARAMETERS_JSON: &str = {raw_literal(parameters)};\n"
        )
    generated = "".join(blocks)
    status = write_or_check(rustfmt(generated, ".rs"), OUT)
    if status != 0:
        return status


    subagent_blocks = [SUBAGENT_HEADER]
    for tool, (stem, package) in SUBAGENT_TOOLS.items():
        description, _, parsed = extract_tool_scoped(catalog, package, tool)
        description = brand_map(description)
        parameters = brand_map(json.dumps(parsed, indent=2, ensure_ascii=False))
        subagent_blocks.append(
            f"\n/// The `{tool}` tool description (catalog-verbatim; the"
            f" dsh `{package}` package section).\n"
        )
        subagent_blocks.append(
            f"pub const {stem}_DESCRIPTION: &str = {raw_literal(description)};\n"
        )
        subagent_blocks.append(
            f"\n/// The `{tool}` parameter table (the json block, verbatim).\n"
        )
        subagent_blocks.append(
            f"pub const {stem}_PARAMETERS_JSON: &str = {raw_literal(parameters)};\n"
        )
    with open(
        os.path.join(source_root, "packages", "subagent", "tool-subagent", "src", "index.ts"),
        encoding="utf-8",
    ) as handle:
        source = handle.read()
    head, tail = extract_subagent_section(source)
    subagent_blocks.append(
        "\n/// The `tool:subagent` prompt-section text before the visible-names"
        " interpolation (the dsh source template, source-verbatim; the consumer"
        " composes HEAD + the visible names + TAIL).\n"
    )
    subagent_blocks.append(
        f"pub const SUBAGENT_SECTION_TEXT_HEAD: &str = {raw_literal(brand_map(head))};\n"
    )
    subagent_blocks.append(
        "\n/// The `tool:subagent` prompt-section text after the visible-names"
        " interpolation (the dsh source template, source-verbatim).\n"
    )
    subagent_blocks.append(
        f"pub const SUBAGENT_SECTION_TEXT_TAIL: &str = {raw_literal(brand_map(tail))};\n"
    )
    with open(
        os.path.join(source_root, "packages", "subagent", "subagent", "src", "child-agent.ts"),
        encoding="utf-8",
    ) as handle:
        child_agent = handle.read()
    delegation_context = brand_map(extract_subagent_delegation_context(child_agent))
    subagent_blocks.append(
        "\n/// The `subagent:delegation` runtime-context statement every in-process"
        " child carries (the dsh `SUBAGENT_DELEGATION_CONTEXT` constant in"
        " child-agent.ts, source-verbatim).\n"
    )
    subagent_blocks.append(
        f"pub const SUBAGENT_DELEGATION_CONTEXT: &str = {raw_literal(delegation_context)};\n"
    )
    subagent_generated = "".join(subagent_blocks)
    lsp_generated = "".join(lsp_blocks)
    status = write_or_check(rustfmt(lsp_generated, ".rs"), OUT_LSP)
    if status != 0:
        return status
    worktree_generated = "".join(worktree_blocks)
    status = write_or_check(rustfmt(worktree_generated, ".rs"), OUT_WORKTREE)
    if status != 0:
        return status
    workflow_generated = "".join(workflow_blocks)
    status = write_or_check(rustfmt(workflow_generated, ".rs"), OUT_WORKFLOW_TOOL)
    if status != 0:
        return status
    return write_or_check(rustfmt(subagent_generated, ".rs"), OUT_SUBAGENT)


def write_or_check(canonical, out):
    """Writes the artifact, or diffs it under --check."""
    if "--check" in sys.argv[1:]:
        with open(out, encoding="utf-8") as handle:
            current = handle.read()
        if current != canonical:
            diff = difflib.unified_diff(
                current.splitlines(),
                canonical.splitlines(),
                fromfile=f"{out} (on disk)",
                tofile=f"{out} (regenerated)",
                lineterm="",
            )
            print("\n".join(diff), file=sys.stderr)
            print(
                "generate-tool-catalog --check reported drift: rerun "
                "scripts/generate-tool-catalog.py",
                file=sys.stderr,
            )
            return 1
        return 0
    with open(out, "w", encoding="utf-8") as handle:
        handle.write(canonical)
    return 0


def rustfmt(text, suffix):
    """Normalizes one generated file through rustfmt.

    The on-disk artifact must be stable under `cargo fmt`, so the
    generator's canonical output IS the rustfmt-formatted text.
    """
    with tempfile.NamedTemporaryFile("w", suffix=suffix, delete=False, encoding="utf-8") as handle:
        handle.write(text)
        name = handle.name
    try:
        subprocess.run(
            ["rustfmt", "--edition", "2024", name],
            check=True,
            capture_output=True,
        )
        with open(name, encoding="utf-8") as handle:
            return handle.read()
    finally:
        os.unlink(name)


if __name__ == "__main__":
    sys.exit(emit())
