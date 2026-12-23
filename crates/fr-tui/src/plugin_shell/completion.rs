use super::{HostLink, fetch_disabled_modules, fetch_preset_rows};
use crate::availability::CommandAvailability;
use crate::complete::CompletionItem;
use crate::complete::MAX_FILE_CANDIDATES;
use crate::complete::fuzzy_score;
use crate::complete::is_excluded_directory;
use crate::complete::rank_files;
use crate::complete::score_candidate;
use crate::complete::visible_for_global_query;
use crate::model::CompletionKind;
use crate::model::CompletionQuery;
use crate::model::Model;
use serde_json::Value;
use serde_json::json;
use std::collections::VecDeque;
use std::path::Path;
use std::path::PathBuf;
use std::sync::Arc;

/// Dynamic values shown after command completion descriptions (the pi
/// `<current value> — ...` hint).
#[derive(Debug, Clone, Default)]
pub(super) struct CompletionHints {
    pub(super) route: Option<String>,
    pub(super) show_reasoning: Option<bool>,
    pub(super) agent_preset: Option<String>,
    pub(super) permission: Option<String>,
    pub(super) disabled_modules: Option<Arc<std::collections::BTreeSet<String>>>,
}

/// Captures the current route/display values for command completions.
pub(super) fn completion_hints(model: &Model) -> CompletionHints {
    let route = model
        .provider
        .as_ref()
        .zip(model.model.as_ref())
        .map(|(provider, model_id)| {
            model.reasoning_effort.as_ref().map_or_else(
                || format!("{provider}/{model_id}"),
                |effort| format!("{provider}/{model_id} ({effort})"),
            )
        });
    CompletionHints {
        route,
        show_reasoning: Some(model.show_reasoning),
        agent_preset: model.agent_preset.clone(),
        permission: Some(model.preset.clone()),
        disabled_modules: None,
    }
}

/// Computes the candidate universe for one due completion query.
pub(super) fn completion_items(
    link: &HostLink,
    session: &str,
    cwd: &str,
    query: &CompletionQuery,
    hints: &CompletionHints,
) -> (Vec<CompletionItem>, Option<String>) {
    match query.kind {
        CompletionKind::Command => {
            command_completion_items_with_hints(link, session, &query.query, hints)
        }
        CompletionKind::File => (file_completion_items(Path::new(cwd), &query.query), None),
        CompletionKind::Path => (path_completion_items(Path::new(cwd), &query.query), None),
    }
}

/// One locally served command row ranked for a `/` query: the dsh
/// `commandCtx.commands` registry face with the name and description
/// verbatim.
pub(super) fn local_command_row(
    name: &str,
    description: &str,
    query: &str,
) -> Option<(i64, String, String)> {
    let score = fuzzy_score(name, query)?;
    Some((score, format!("/{name}"), description.to_owned()))
}

/// The commands service descriptors ranked for one `/` query, plus the
/// diagnostic of a skills-catalog refusal (the commands service itself stays
/// silent exactly as before — a composition without it is a supported shape,
/// while a `skills` selector that exists on the export table but refuses is a
/// wiring signal worth one line).
#[cfg(test)]
pub(super) fn command_completion_items(
    link: &HostLink,
    session: &str,
    query: &str,
) -> (Vec<CompletionItem>, Option<String>) {
    command_completion_items_with_hints(link, session, query, &CompletionHints::default())
}

/// Appends the live current value to known command descriptions.
pub(super) fn decorate_command_descriptions(items: &mut [CompletionItem], hints: &CompletionHints) {
    for item in items {
        let suffix = match item.label.as_str() {
            "/model" => hints.route.clone(),
            "/details" => hints
                .show_reasoning
                .map(|on| format!("reasoning {}", if on { "on" } else { "off" })),
            "/preset" => hints.agent_preset.clone(),
            "/permission" => hints.permission.clone(),
            _ => None,
        };
        if let Some(suffix) = suffix {
            if item.description.is_empty() {
                item.description = format!("— {suffix}");
            } else {
                item.description = format!("{} — {suffix}", item.description);
            }
        }
    }
}

pub(super) fn command_completion_items_with_hints(
    link: &HostLink,
    session: &str,
    query: &str,
    hints: &CompletionHints,
) -> (Vec<CompletionItem>, Option<String>) {
    let Ok(bytes) = serde_json::to_vec(&json!({ "agent": session })) else {
        return (Vec::new(), None);
    };
    let Ok(reply) = link.require(
        fr_wire::services::commands::SERVICE_NAME,
        fr_wire::services::commands::METHOD_LIST,
        &bytes,
    ) else {
        return (Vec::new(), None);
    };
    let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
        return (Vec::new(), None);
    };
    let availability = command_availability(link, hints);
    let mut scored: Vec<(i64, String, String)> = value
        .get("commands")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let name = row.get("name")?.as_str()?;
                    if !availability.allows_command(name) {
                        return None;
                    }
                    let score = fuzzy_score(name, query)?;
                    let description = row
                        .get("description")
                        .and_then(Value::as_str)
                        .unwrap_or("")
                        .to_owned();
                    Some((score, format!("/{name}"), description))
                })
                .collect()
        })
        .unwrap_or_default();
    for (name, description) in LOCAL_COMMANDS {
        if !availability.allows_command(name) {
            continue;
        }
        if let Some(row) = local_command_row(name, description, query) {
            scored.push(row);
        }
    }
    // Skills are named with the same leading slash, so one directory answers
    // both. The pre-step gesture pass recognizes a leading `/name` and injects
    // the skill body, which means a skill row here is a real, loadable pick —
    // not a suggestion the submit face then ignores.
    let (skill_rows, diagnostic) = if availability.allows_skills() {
        skill_completion_rows(link, session, query)
    } else {
        (Vec::new(), None)
    };
    scored.extend(skill_rows);
    scored.sort_by(|left, right| left.0.cmp(&right.0).then(left.1.cmp(&right.1)));
    let mut items: Vec<CompletionItem> = scored
        .into_iter()
        .map(|(_, label, description)| CompletionItem { label, description })
        .collect();
    decorate_command_descriptions(&mut items, hints);
    (items, diagnostic)
}

/// Resolves the active preset rows and loaded-patch-disabled modules for one
/// completion pass. A missing face degrades to permissive checks.
pub(super) fn command_availability(
    link: &HostLink,
    hints: &CompletionHints,
) -> CommandAvailability {
    let preset_rows = hints
        .agent_preset
        .as_deref()
        .and_then(|preset| fetch_preset_rows(link, preset));
    let disabled_modules = hints
        .disabled_modules
        .as_deref()
        .cloned()
        .unwrap_or_else(|| fetch_disabled_modules(link));
    CommandAvailability::new(preset_rows, disabled_modules)
}

/// The local commands the TUI serves without the commands service, with the
/// one-line descriptions the menu shows.
///
/// `/details` toggles view state; `/clear` starts a fresh session; `/exit`
/// ends the process; `/preset` lists or sets the Agent preset. They are
/// listed here because the commands service knows none of them (the
/// local-interception policy, PRD 19.2 item 52).
pub(super) const LOCAL_COMMANDS: &[(&str, &str)] = &[
    ("attach", "Browse and attach a file to the next prompt"),
    ("archive", "Archive this session"),
    ("changes", "Show this session's latest workspace changes"),
    ("clear", "Start a new conversation"),
    ("config", "Inspect a settings namespace"),
    (
        "details",
        "Select tool-card visibility and reasoning display",
    ),
    ("exit", "Exit Fly Rafter"),
    ("export", "Write this session's log to a file"),
    ("files", "Browse the workspace or preview a text file"),
    ("fork", "Fork this session at a durable point"),
    ("hotkeys", "Show the current keybindings"),
    ("jobs", "Inspect, preview, or kill background jobs"),
    ("key", "Inspect or store a provider credential"),
    ("mcp", "List active MCP servers"),
    ("model", "Pick or switch the model route"),
    ("new", "Start a new conversation"),
    ("pin", "Pin this session"),
    ("plugins", "List the current profile's plugin rows"),
    ("preset", "Pick the Agent preset for this session"),
    ("queue", "Inspect, drop, edit, or steer queued prompts"),
    ("rename", "Rename this session"),
    ("resume", "Pick a stored session to resume"),
    ("schedule", "List, inspect, or delete reminders"),
    ("settings", "Open the interactive TUI settings"),
    ("status", "Show session diagnostics"),
    ("terminal", "List, open, or close this session's terminal"),
    ("theme", "Select the terminal theme (auto/dark/light)"),
    ("tree", "Show this folder's session lineage tree"),
    ("workflows", "List workflow runs and inspect their logs"),
    (
        "tui-mode",
        "Switch between fullscreen and regular TUI modes",
    ),
    ("unarchive", "Restore this session from the archive"),
    ("unpin", "Drop this session's pin"),
];

/// The user-invocable skills ranked for one `/` query, plus the diagnostic
/// of a catalog refusal.
///
/// The catalog comes from the `skills` service. A refusal still yields no
/// rows, but it is reported rather than swallowed: the same cross-plugin
/// wire break that kept skills out of the menu was invisible in the UI and
/// could only be found with a live probe, so the caller surfaces the reason
/// once instead of leaving the menu silently short.
pub(super) fn skill_completion_rows(
    link: &HostLink,
    session: &str,
    query: &str,
) -> (Vec<(i64, String, String)>, Option<String>) {
    let bytes = match serde_json::to_vec(&json!({ "session": session })) {
        Ok(bytes) => bytes,
        Err(error) => {
            return (
                Vec::new(),
                Some(format!("skill catalog request encode failed: {error}")),
            );
        }
    };
    let reply = match link.require(
        fr_wire::services::skills::SERVICE_NAME,
        fr_wire::services::skills::METHOD_LIST,
        &bytes,
    ) {
        Ok(reply) => reply,
        Err(error) => {
            return (
                Vec::new(),
                Some(format!("skill catalog unavailable: {error}")),
            );
        }
    };
    let value = match serde_json::from_slice::<Value>(&reply) {
        Ok(value) => value,
        Err(error) => {
            return (
                Vec::new(),
                Some(format!("skill catalog reply decode failed: {error}")),
            );
        }
    };
    let rows = value
        .get("skills")
        .and_then(Value::as_array)
        .map(|rows| {
            rows.iter()
                .filter_map(|row| {
                    let name = row.get("name")?.as_str()?;
                    let score = fuzzy_score(name, query)?;
                    let description = row
                        .get("description")
                        .and_then(Value::as_str)
                        .filter(|text| !text.is_empty())
                        .or_else(|| row.get("whenToUse").and_then(Value::as_str))
                        .unwrap_or("skill")
                        .to_owned();
                    Some((score, format!("/{name}"), description))
                })
                .collect()
        })
        .unwrap_or_default();
    (rows, None)
}

/// The maximum entries retained in one workspace candidate index (the dsh
/// `DEFAULT_FILE_SEARCH_MAX_ENTRIES`).
pub(super) const MAX_INDEX_ENTRIES: usize = 50_000;

/// The ranked candidate menu for one `@` query (the dsh `WorkspaceFileSearch`
/// two routes): a query carrying `/` lists ONE live directory, a bare word
/// ranks the bounded workspace index. The split is the root fix for the
/// reported `@doc/` defect — a directory-level query must never depend on
/// what survived a whole-tree budget. The `_for_tests` twin exists for the
/// integration suite; the production caller is `completion_items`.
pub(super) fn file_completion_items(root: &Path, query: &str) -> Vec<CompletionItem> {
    let items = if query.contains('/') {
        let (directory, fragment) = match query.rsplit_once('/') {
            Some((directory, fragment)) => (directory, fragment),
            None => ("", query),
        };
        list_directory_candidates(root, directory, fragment)
    } else {
        let paths = project_paths_respecting_ignore(root);
        rank_files(
            &paths
                .iter()
                .filter(|path| visible_for_global_query(path, query))
                .cloned()
                .collect::<Vec<_>>(),
            query,
        )
    };
    items
        .into_iter()
        .map(|path| CompletionItem {
            label: path.clone(),
            description: path,
        })
        .collect()
}

/// Project paths for bare `@` queries: `git ls-files` honors `.gitignore`
/// (cached + untracked non-ignored entries, directories synthesized from
/// their files), falling back to the in-process bounded traversal when git
/// is unavailable or the directory is not a repository.
pub(super) fn project_paths_respecting_ignore(root: &Path) -> Vec<String> {
    let output = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args([
            "ls-files",
            "--cached",
            "--others",
            "--exclude-standard",
            "-z",
        ])
        .output();
    if let Ok(output) = output
        && output.status.success()
    {
        let mut paths: std::collections::BTreeSet<String> = std::collections::BTreeSet::new();
        for raw in output.stdout.split(|&byte| byte == 0) {
            let Ok(path) = std::str::from_utf8(raw) else {
                continue;
            };
            if path.is_empty() {
                continue;
            }
            paths.insert(path.to_owned());
            let mut current = path;
            while let Some((parent, _)) = current.rsplit_once('/') {
                paths.insert(format!("{parent}/"));
                current = parent;
            }
            if paths.len() >= MAX_INDEX_ENTRIES {
                break;
            }
        }
        if !paths.is_empty() {
            return paths.into_iter().collect();
        }
    }
    collect_project_paths(root)
}

/// Ordinary path-token completion (`./`, `../`, `~/`, relative or absolute):
/// lists the directory before the last slash and keeps the typed prefix on
/// every candidate so applying a row replaces the whole token correctly.
pub(super) fn path_completion_items(root: &Path, query: &str) -> Vec<CompletionItem> {
    let Some((directory, fragment)) = query.rsplit_once('/') else {
        return Vec::new();
    };
    let display_prefix = if directory.is_empty() {
        "/".to_owned()
    } else {
        format!("{directory}/")
    };
    let base = if directory == "~" {
        let Some(home) = fr_config::process::var_os("HOME") else {
            return Vec::new();
        };
        PathBuf::from(home)
    } else if let Some(rest) = directory.strip_prefix("~/") {
        let Some(home) = fr_config::process::var_os("HOME") else {
            return Vec::new();
        };
        PathBuf::from(home).join(rest)
    } else if directory.starts_with('/') {
        PathBuf::from(directory)
    } else if directory.is_empty() {
        PathBuf::from("/")
    } else {
        root.join(directory)
    };
    let Ok(entries) = std::fs::read_dir(&base) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    let fragment_hidden = fragment.starts_with('.');
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && !fragment_hidden {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if is_excluded_directory(&name) {
                continue;
            }
            rows.push(format!("{display_prefix}{name}/"));
        } else if kind.is_file() {
            rows.push(format!("{display_prefix}{name}"));
        }
    }
    let mut scored: Vec<(i64, usize, &String)> = rows
        .iter()
        .filter_map(|path| {
            let score = score_candidate(path, path.ends_with('/'), fragment)?;
            Some((score, path.chars().count(), path))
        })
        .collect();
    scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)));
    scored.truncate(MAX_FILE_CANDIDATES);
    scored
        .into_iter()
        .map(|(.., path)| CompletionItem {
            label: path.clone(),
            description: path.clone(),
        })
        .collect()
}

/// The integration-suite face of the `@` candidate ranking.
///
/// The unit tests drive the same function in-crate; the scenarios suite is
/// a separate crate and cannot see a private item, so this public twin
/// forwards.
#[must_use]
pub fn file_completion_items_for_tests(root: &Path, query: &str) -> Vec<CompletionItem> {
    file_completion_items(root, query)
}

/// Lists ONE live directory for a `@dir/fragment` query (the dsh
/// `listDirectory` route): direct children only, ranked by the shared score
/// table. A hidden child (dot segment) surfaces only when the fragment
/// itself starts with a dot; excluded directory names never surface. The
/// directory must resolve INSIDE the root — any `..` or absolute escape
/// answers nothing rather than listing the host filesystem.
pub(super) fn list_directory_candidates(
    root: &Path,
    directory: &str,
    fragment: &str,
) -> Vec<String> {
    if directory.split('/').any(is_excluded_directory) {
        return Vec::new();
    }
    // The display prefix keeps the trailing slash the query carried, so the
    // applied rows read `doc/prd.md`, not `docprd.md`.
    let prefix = format!("{directory}/");
    let mut absolute = root.to_path_buf();
    for segment in directory.split('/').filter(|segment| !segment.is_empty()) {
        if segment == ".." {
            return Vec::new();
        }
        absolute.push(segment);
    }
    let Ok(entries) = std::fs::read_dir(&absolute) else {
        return Vec::new();
    };
    let mut rows = Vec::new();
    let fragment_hidden = fragment.starts_with('.');
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') && !fragment_hidden {
            continue;
        }
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            if is_excluded_directory(&name) {
                continue;
            }
            rows.push(format!("{prefix}{name}/"));
        } else if kind.is_file() {
            rows.push(format!("{prefix}{name}"));
        }
    }
    let mut scored: Vec<(i64, usize, &String)> = rows
        .iter()
        .filter_map(|path| {
            let score = score_candidate(path, path.ends_with('/'), fragment)?;
            Some((score, path.chars().count(), path))
        })
        .collect();
    let fragment_is_empty = fragment.is_empty();
    scored.sort_by(|a, b| {
        b.0.cmp(&a.0).then_with(|| a.1.cmp(&b.1)).then_with(|| {
            // The dsh rankCandidates length key neuters on an empty
            // query (a bare `@doc/` lists; length carries no signal).
            if fragment_is_empty {
                std::cmp::Ordering::Equal
            } else {
                a.2.cmp(b.2)
            }
        })
    });
    scored.truncate(MAX_FILE_CANDIDATES);
    scored.into_iter().map(|(.., path)| path.clone()).collect()
}

/// Walks one project tree breadth-first into the bare-query candidate index
/// (the dsh `scanWorkspace`): entries sorted per directory, directories and
/// files share the entry budget with no depth cap, excluded directory names
/// are never traversed or offered. An unreadable branch contributes nothing.
pub(super) fn collect_project_paths(root: &Path) -> Vec<String> {
    let mut out = Vec::new();
    let mut queue: VecDeque<(PathBuf, String)> = VecDeque::new();
    queue.push_back((root.to_path_buf(), String::new()));
    while let Some((dir, relative)) = queue.pop_front() {
        if out.len() >= MAX_INDEX_ENTRIES {
            break;
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        let mut rows: Vec<(std::fs::DirEntry, String)> = entries
            .flatten()
            .map(|entry| {
                let name = entry.file_name().to_string_lossy().into_owned();
                (entry, name)
            })
            .collect();
        rows.sort_by(|a, b| a.1.cmp(&b.1));
        for (entry, name) in rows {
            if out.len() >= MAX_INDEX_ENTRIES {
                break;
            }
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            let path = if relative.is_empty() {
                name.clone()
            } else {
                format!("{relative}/{name}")
            };
            if kind.is_dir() {
                if is_excluded_directory(&name) {
                    continue;
                }
                out.push(format!("{path}/"));
                queue.push_back((entry.path(), path));
            } else if kind.is_file() {
                out.push(path);
            }
        }
    }
    out
}

/// The `.git` marker/HEAD files are single small lines; the bound keeps a
/// corrupt or hostile path from making the UI tick allocate unbounded bytes.
const GIT_METADATA_LIMIT: u64 = 64 * 1024;

/// Reads the current git branch for the header (best effort; a non-repo or
/// detached HEAD simply omits the segment). Reading `.git/HEAD` directly
/// avoids spawning `git` on the UI tick and supports worktree `.git` files.
pub(super) fn read_git_branch(cwd: &str) -> Option<String> {
    let git_dir = git_dir_from_marker(Path::new(cwd))?;
    let head =
        fr_fs_util::read_to_string_bounded(git_dir.join("HEAD"), GIT_METADATA_LIMIT, "git HEAD")
            .ok()?;
    branch_from_head(&head)
}

/// Resolves the git directory for `start`, following `.git` gitdir files
/// used by linked worktrees and submodules.
fn git_dir_from_marker(start: &Path) -> Option<PathBuf> {
    let mut cursor = Some(start);
    while let Some(dir) = cursor {
        let marker = dir.join(".git");
        if marker.is_dir() {
            return Some(marker);
        }
        if marker.is_file() {
            let contents =
                fr_fs_util::read_to_string_bounded(&marker, GIT_METADATA_LIMIT, "gitdir marker")
                    .ok()?;
            let rest = contents.trim().strip_prefix("gitdir:")?.trim();
            let path = Path::new(rest);
            return Some(if path.is_absolute() {
                path.to_path_buf()
            } else {
                dir.join(path)
            });
        }
        cursor = dir.parent();
    }
    None
}

/// Extracts the symbolic branch name from a `.git/HEAD` payload.
fn branch_from_head(head: &str) -> Option<String> {
    let name = head.trim().strip_prefix("ref: refs/heads/")?;
    if name.is_empty() {
        None
    } else {
        Some(name.to_owned())
    }
}
