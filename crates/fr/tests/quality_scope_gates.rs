// Rust guideline compliant 2026-11-08
//! Quality and scope gates (the Phase 22c batch): the REQ-FR-QUALITY and
//! REQ-FR-SCOPE contract scenarios bound to real tests.
//!
//! Every scanner here is hand-rolled (no regex dependency): comments and
//! all Rust literal forms (strings, raw strings, byte strings, char
//! literals) are blanked before identifier scans, so only live code is
//! judged. Exemption faces are frozen by ruling: `fr-wire` carries the
//! verbatim wire layer, `catalog_gen.rs`/`help_text.rs` are generated
//! artifacts, and `fr-sandbox/src/win` mirrors the Win32 FFI field names
//! of the external `windows_sys` types (rustc's `non_snake_case` only
//! lints local definitions, never foreign field accesses).

use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Mutex, MutexGuard, PoisonError};

use fr::assembly::{BootInvocation, boot, compile_stage, shutdown_tree};
use fr_config::{EnvSnapshot, EvalContext};
use serde_json::Value;

/// The PRD 4.4 service-seam roster (23 names, dsh verbatim).
const PRD_44_SEAM_NAMES: &[&str] = &[
    "llm",
    "tools",
    "fs",
    "shell",
    "terminals",
    "subprocess",
    "sandbox",
    "sandbox-policy",
    "web",
    "lsp",
    "jobs",
    "subagents",
    "goals",
    "session-title",
    "session-persistence",
    "spill-store",
    "mcp-resources",
    "agent",
    "credentials",
    "system-prompt",
    "approval",
    "permission-presets",
    "guard-timeout",
    "guard-repeat-reminder",
];

/// The 4.4 roster names whose fr carrier is a baked tool row inside
/// `fr-tools-builtin`, not a standalone service seam.
const PRD_44_TOOL_CARRIED_SEAMS: &[&str] = &["web", "goals"];

/// The 4.4 roster names excluded from implementation. The session-title
/// generation face joined the implementation at REQ-FR-SESSION-24
/// (decision 50, 2026-11-10), so the ruling-6A exclusion is empty today.
const PRD_44_EXCLUDED_SEAMS: &[&str] = &[];

/// The frozen fr-wire service-name extension set (the M1 seams beyond
/// the dsh roster, bidirectionally pinned against the const values).
const FR_WIRE_SERVICE_NAMES: &[&str] = &[
    "agent",
    // The default model selection seam (the dsh `agentDefaultModel` twin):
    // every Agent entry point reads it at creation time.
    "agent-default-model",
    "approval",
    "attachments",
    // The auxiliary-model slot resolution seam (dsh 0.4 `auxiliaryModel`).
    "auxiliaryModel",
    "commands",
    "compaction",
    "credentials",
    "fs",
    "goals",
    "hooks-claude-code",
    "hooks-codex",
    // VSCode selection sensing (fr-tui bundle row, provide `ide`).
    "ide",
    "jobs",
    "llm",
    "llm-anthropic",
    "lsp",
    "lsp-stdio",
    "llm-deepseek",
    "llm-openai",
    "mcp",
    // The MCP manager fleet seam (dsh 0.4 `mcpManager`).
    "mcpManager",
    "mcp-resources",
    "permission-presets",
    "plan-mode",
    "ptcRuntime",
    "sandbox",
    "sandbox-policy",
    // The session-data State Map seam (Phase 3 layering: fr-session-store).
    "session-data",
    "session-environment",
    "session-folds",
    "session-persistence",
    "session-projections",
    "session-query",
    // The standalone session full-text search seam (dsh 0.4 `session-search`).
    "session-search",
    // The optional startup auto-resume seam (dsh 0.4 `sessionAutoResume`).
    "sessionAutoResume",
    "session-stats",
    "session-title",
    "shell",
    "skills",
    "spill-store",
    "storage-domain",
    "subagents",
    "subprocess",
    // The SSH connection and its three remote provider faces (PRD 19.2 entry 141).
    "ssh",
    "fs-ssh",
    "subprocess-ssh",
    "sandbox-ssh",
    "system-prompt",
    "terminals",
    "time-context",
    "token-meter",
    "tools",
    // The builtin-tools face (the per-artifact method space's shared
    // constants; the 2026-11-29 preset-mode slice's search-caps write
    // face — the wire contract the executor addresses).
    "builtin-tools",
    "user-questions",
    "working-directory",
    // The workflow engine, library and tool faces (PRD 19.2 entry 134;
    // plugin-first Studio decision 151).
    "workflow-tool",
    "workflowEngine",
    "workflowLibrary",
    // The generic full-screen surface host seam owned by fr-tui.
    "tui-view",
    // The worktree service pair (PRD 19.2 entry 134 scope expansion).
    "worktrees",
    // The webhook runtime and GitHub adapter faces (PRD 19.2 entry 139).
    "webhook-github",
    "webhookRuntime",
    // The dsh 0.4 Office tool and skill-provider faces.
    "document-tools",
    "skill-office",
    "execHosts",
    "execHostPolicy",
    // M5 Web rows (appendix v3 §9.1; PRD 4.4 amended 2026-11-23).
    "agentPresets",
    "connection",
    "messageFeedback",
    "officeKit",
    "pluginInventory",
    "pluginManager",
    "remoteAccess",
    "schedule",
    "sessionFeedback",
    "settings",
    "typertGateway",
    "webApi",
    "webApp",
    "webServer",
    "workspace",
    "workspaceChanges",
    "workspaceFiles",
];

/// The PRD 4.4 event roster (the eight dsh events plus the fr-added
/// `agent/user-admitted` notification, Q102-prime-A).
const PRD_44_EVENT_NAMES: &[&str] = &[
    "agent/pre-step",
    "agent/request",
    "agent/request-finish",
    "agent/assistant-stream",
    "agent/turn-stopping",
    "tools/pre-execute",
    "tools/execute",
    "tools/post-execute",
    "agent/user-admitted",
];

/// The PRD 19.1 exclusion names (exact assembly-name match).
const PRD_191_EXCLUDED_NAMES: &[&str] = &[
    "voice-input",
    "speech-to-text",
    "spawn_teammate",
    "team_task",
    "wait_agent",
    "browser-use",
    "computer-use",
    "stagehand",
    "ralph",
    "plugin_market",
    "electron",
    "ptc-runtime-python",
    "session-format",
    "subagent-claude-code",
    "subagent-codex",
];

/// The entry crates no domain crate may depend on (PRD 4.5 direction).
const ENTRY_CRATES: &[&str] = &["fr-headless", "fr-tui", "fr-acp", "fr-sdk"];

/// Serializes the tests that touch the process-global `FR_HOME` (the
/// `host_boot` per-test gate precedent): the catalog boot's plugins read
/// it during activation, so a staged home must never overlap another
/// test's storage writes.
static FR_HOME_GATE: Mutex<()> = Mutex::new(());

fn home_gate() -> MutexGuard<'static, ()> {
    FR_HOME_GATE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A throwaway `FR_HOME` (removed and restored on drop; the `host_boot`
/// precedent). Every user holds [`FR_HOME_GATE`] for its whole body.
struct TempHome(PathBuf, Option<std::ffi::OsString>);

impl TempHome {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("fr-22c-{label}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(&dir).expect("temp home created");
        let previous = std::env::var_os("FR_HOME");
        // SAFETY: every FR_HOME-reading test in this binary holds
        // `FR_HOME_GATE` for its whole body, so no sibling observes a
        // torn value; the variable is the deployment channel the
        // composition home resolution reads.
        unsafe { std::env::set_var("FR_HOME", &dir) };
        Self(dir, previous)
    }

    fn path(&self) -> &Path {
        &self.0
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
        // SAFETY: the gate is still held while locals drop in reverse
        // order (this guard outlives the test body), and the variable is
        // restored to exactly the pre-test value.
        unsafe {
            match &self.1 {
                Some(value) => std::env::set_var("FR_HOME", value),
                None => std::env::remove_var("FR_HOME"),
            }
        }
    }
}

/// Restores the file's bytes on drop, whatever the test outcome.
struct RestoreOnDrop<'a> {
    path: &'a Path,
    bytes: Vec<u8>,
}

impl Drop for RestoreOnDrop<'_> {
    fn drop(&mut self) {
        let _ = std::fs::write(self.path, &self.bytes);
    }
}

/// The workspace root (this crate lives at `crates/fr`).
fn workspace_root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/fr has a parent")
        .parent()
        .expect("the workspace root")
        .to_path_buf()
}

/// The local dougong checkout the PRD pins as the base reference.
fn dougong_root() -> PathBuf {
    let root = std::env::var("DOUGONG_SOURCE").map_or_else(
        |_| {
            let home = std::env::var("HOME").expect("HOME locates the dougong checkout");
            Path::new(&home).join("project/dougong")
        },
        PathBuf::from,
    );
    assert!(
        root.join("Cargo.toml").is_file(),
        "the dougong checkout is missing at {} (PRD base reference; set DOUGONG_SOURCE to override)",
        root.display()
    );
    root
}

/// The dsh checkout the environment pins (fail-loud like verify.rs).
fn dsh_source() -> String {
    std::env::var("FR_DSH_SOURCE").expect("set FR_DSH_SOURCE to the deepseek-harness checkout")
}

/// Every Rust source file under `crates/*/src`, minus the frozen
/// exemption faces.
fn rust_sources() -> Vec<PathBuf> {
    let mut out = Vec::new();
    let crates = workspace_root().join("crates");
    let entries = std::fs::read_dir(&crates).expect("crates directory readable");
    for entry in entries {
        let entry = entry.expect("crate directory entry");
        let src = entry.path().join("src");
        if src.is_dir() {
            collect_rs(&src, &mut out);
        }
    }
    out.sort();
    out
}

fn collect_rs(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("source directory readable") {
        let path = entry.expect("source entry").path();
        if path.is_dir() {
            collect_rs(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            let text = path.to_string_lossy();
            if text.ends_with("catalog_gen.rs") || text.ends_with("help_text.rs") {
                continue;
            }
            if text.contains("fr-sandbox/src/win/") {
                // Win32 FFI field mirrors of the external windows_sys
                // types (foreign field names, never local definitions).
                continue;
            }
            if text.contains("fr-wire/src/") {
                // The verbatim wire layer (PRD 5.1 exemption face).
                continue;
            }
            out.push(path);
        }
    }
}

/// Blanks comments and every literal form, keeping live-code tokens
/// (newlines preserved so line scans still align).
fn code_only(text: &str) -> String {
    let bytes = text.as_bytes();
    let total = bytes.len();
    let mut out = String::with_capacity(text.len());
    let mut pos = 0;
    while pos < total {
        let byte = bytes[pos];
        let peek = bytes.get(pos + 1).copied().unwrap_or(0);
        if byte == b'/' && peek == b'/' {
            let end = find(bytes, pos, b'\n');
            out.push_str(&" ".repeat(end - pos));
            pos = end;
        } else if byte == b'/' && peek == b'*' {
            let mut depth = 1;
            let mut cursor = pos + 2;
            while cursor < total && depth > 0 {
                if bytes[cursor] == b'/' && bytes.get(cursor + 1) == Some(&b'*') {
                    depth += 1;
                    cursor += 2;
                } else if bytes[cursor] == b'*' && bytes.get(cursor + 1) == Some(&b'/') {
                    depth -= 1;
                    cursor += 2;
                } else {
                    cursor += 1;
                }
            }
            out.push_str(&blank_preserve_newlines(&text[pos..cursor]));
            pos = cursor;
        } else if starts_string(bytes, pos) {
            let (content_start, terminator) = string_span(bytes, pos);
            let end = skip_literal(bytes, content_start, terminator);
            out.push_str(&blank_preserve_newlines(&text[pos..end]));
            pos = end;
        } else if byte == b'\'' {
            if peek == b'\\' {
                let mut cursor = pos + 2;
                while cursor < total && bytes[cursor] != b'\'' {
                    cursor += 1;
                }
                let end = (cursor + 1).min(total);
                out.push_str(&blank_preserve_newlines(&text[pos..end]));
                pos = end;
            } else if bytes.get(pos + 2) == Some(&b'\'') {
                out.push_str(&blank_preserve_newlines(&text[pos..pos + 3]));
                pos += 3;
            } else {
                // A lifetime: blank the quote only, keep the name.
                out.push(' ');
                pos += 1;
            }
        } else {
            out.push(byte as char);
            pos += 1;
        }
    }
    out
}

fn find(bytes: &[u8], from: usize, target: u8) -> usize {
    bytes[from..]
        .iter()
        .position(|byte| *byte == target)
        .map_or(bytes.len(), |pos| from + pos)
}

fn blank_preserve_newlines(slice: &str) -> String {
    slice
        .chars()
        .map(|ch| if ch == '\n' { '\n' } else { ' ' })
        .collect()
}

#[derive(Debug, Clone, Copy)]
enum Terminator {
    Raw(usize),
    Normal(usize),
}

/// End position of a literal skipped per its terminator form.
const fn skip_literal(bytes: &[u8], content_start: usize, terminator: Terminator) -> usize {
    let total = bytes.len();
    match terminator {
        Terminator::Raw(hashes) => {
            let mut probe = content_start;
            while probe < total {
                if bytes[probe] == b'"' {
                    let mut scan = probe + 1;
                    let mut hash_count = 0;
                    while scan < total && bytes[scan] == b'#' {
                        hash_count += 1;
                        scan += 1;
                    }
                    if hash_count == hashes {
                        return scan;
                    }
                }
                probe += 1;
            }
            total
        }
        Terminator::Normal(mut cursor) => {
            while cursor < total {
                match bytes[cursor] {
                    b'\\' => cursor += 2,
                    b'"' => return cursor + 1,
                    _ => cursor += 1,
                }
            }
            cursor
        }
    }
}

/// Whether a string-literal form starts at `i` (after an optional `b`).
fn starts_string(bytes: &[u8], i: usize) -> bool {
    let c = bytes[i];
    if c == b'"' {
        return true;
    }
    if c == b'b' && bytes.get(i + 1) == Some(&b'"') {
        return true;
    }
    if c == b'r' {
        return raw_hashes(bytes, i).is_some();
    }
    if c == b'b' && bytes.get(i + 1) == Some(&b'r') {
        return raw_hashes(bytes, i + 1).is_some();
    }
    false
}

/// Returns `(content_start, terminator)` for the literal at `i`.
fn string_span(bytes: &[u8], i: usize) -> (usize, Terminator) {
    if bytes[i] == b'r' || (bytes[i] == b'b' && bytes.get(i + 1) == Some(&b'r')) {
        let r_pos = if bytes[i] == b'b' { i + 1 } else { i };
        let hashes = raw_hashes(bytes, r_pos).expect("raw string validated by starts_string");
        let quote = r_pos + 1 + hashes;
        (quote + 1, Terminator::Raw(hashes))
    } else {
        let quote = if bytes[i] == b'b' { i + 1 } else { i };
        (quote + 1, Terminator::Normal(quote + 1))
    }
}

/// Counts the `#` run of a raw string starting at the `r` position.
fn raw_hashes(bytes: &[u8], r_pos: usize) -> Option<usize> {
    if bytes.get(r_pos) != Some(&b'r') {
        return None;
    }
    let mut j = r_pos + 1;
    while bytes.get(j) == Some(&b'#') {
        j += 1;
    }
    (bytes.get(j) == Some(&b'"')).then_some(j - r_pos - 1)
}

/// Lowercase-leading camelCase predicate (`maxDepth` yes, `MAX_DEPTH`,
/// `Max`, `m`, `m2` no).
fn is_camel_ident(token: &str) -> bool {
    let mut chars = token.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    if !first.is_ascii_lowercase() {
        return false;
    }
    let rest: Vec<char> = chars.collect();
    if rest.is_empty() || !rest.iter().any(char::is_ascii_uppercase) {
        return false;
    }
    if !rest.iter().any(char::is_ascii_lowercase) {
        return false;
    }
    token.chars().all(|ch| ch.is_ascii_alphanumeric())
}

/// Identifier tokens of live code.
fn code_tokens(code: &str) -> Vec<String> {
    let mut tokens = Vec::new();
    let mut current = String::new();
    for ch in code.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' {
            current.push(ch);
        } else if !current.is_empty() {
            tokens.push(std::mem::take(&mut current));
        }
    }
    if !current.is_empty() {
        tokens.push(current);
    }
    tokens
}

/// Parses one TOML table's key/value pairs (comment-stripped, both
/// bracket styles; values are kept verbatim minus trailing comments).
fn toml_table(text: &str, section: &str) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    let mut active = false;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') {
            let header = line.trim_start_matches('[').trim_end_matches(']');
            active = header == section;
            continue;
        }
        if !active || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let value = strip_toml_comment(value).trim().to_owned();
        out.insert(key.trim().to_owned(), value);
    }
    out
}

/// Dependency-table keys of one manifest (dependencies, dev/build
/// dependencies, and target-qualified dependency tables).
fn dependency_keys(text: &str) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    let mut active = false;
    for raw_line in text.lines() {
        let line = raw_line.trim();
        if line.starts_with('[') {
            let header = line.trim_start_matches('[').trim_end_matches(']').trim();
            active = header == "dependencies"
                || header == "dev-dependencies"
                || header == "build-dependencies"
                || (header.ends_with(".dependencies") && !header.starts_with("workspace.lints"));
            continue;
        }
        if !active || line.starts_with('#') {
            continue;
        }
        let Some((key, _)) = line.split_once('=') else {
            continue;
        };
        out.insert(key.trim().trim_matches('"').to_owned());
    }
    out
}

fn strip_toml_comment(value: &str) -> &str {
    let mut in_string = false;
    for (index, ch) in value.char_indices() {
        match ch {
            '"' => in_string = !in_string,
            '#' if !in_string => return &value[..index],
            _ => {}
        }
    }
    value
}

/// Parses a TOML string-array literal (`["a", "b"]`).
fn toml_string_array(value: &str) -> Vec<String> {
    let trimmed = value.trim();
    let inner = trimmed
        .strip_prefix('[')
        .and_then(|rest| rest.strip_suffix(']'))
        .unwrap_or(trimmed);
    inner
        .split(',')
        .map(|item| item.trim().trim_matches('"').to_owned())
        .filter(|item| !item.is_empty())
        .collect()
}

/// The generated-document subcommands with a native `--check` face.
const CHECK_COMMANDS: &[&str] = &[
    "prompts",
    "headless-help",
    "compaction-prompts",
    "tool-catalog",
    "golden-session",
    "config-catalog",
];

/// 22c binding: the quality-gate wiring runs the fmt leg for real and
/// pins the workspace lints tables into the root manifest (the clippy,
/// test, and doc legs are the workspace CI flow itself).
#[test]
fn quality_gate_wiring_runs_fmt_with_the_lints_table_present() {
    let root = workspace_root();
    let status = Command::new(env!("CARGO"))
        .args(["fmt", "--all", "--", "--check"])
        .current_dir(&root)
        .status()
        .expect("cargo fmt spawns");
    assert!(status.success(), "cargo fmt --check reported drift");
    let manifest = std::fs::read_to_string(root.join("Cargo.toml"))
        .expect("the workspace manifest is readable");
    assert!(
        manifest.contains("[workspace.lints.rust]"),
        "the rust lints table stays wired"
    );
    assert!(
        manifest.contains("[workspace.lints.clippy]"),
        "the clippy lints table stays wired"
    );
}

/// 22c binding: the toolchain pin matches the dougong workspace at
/// patch level with the wasm32-wasip2 and musl targets.
#[test]
fn toolchain_matches_the_dougong_pin() {
    let channel_of = |text: &str| -> String {
        toml_table(text, "toolchain")
            .get("channel")
            .expect("a channel entry")
            .trim_matches('"')
            .to_owned()
    };
    let fr_text = std::fs::read_to_string(workspace_root().join("rust-toolchain.toml"))
        .expect("the fr toolchain file is readable");
    let dg_text = std::fs::read_to_string(dougong_root().join("rust-toolchain.toml"))
        .expect("the dougong toolchain file is readable");
    let fr = toml_table(&fr_text, "toolchain");
    let dg = toml_table(&dg_text, "toolchain");
    assert_eq!(channel_of(&fr_text), "1.99.1", "the fr channel pin");
    assert_eq!(channel_of(&fr_text), channel_of(&dg_text), "channel parity");
    assert_eq!(
        fr.get("components").map(String::as_str),
        dg.get("components").map(String::as_str),
        "component parity"
    );
    let fr_targets = toml_string_array(fr.get("targets").expect("fr targets"));
    let dg_targets = toml_string_array(dg.get("targets").expect("dougong targets"));
    assert_eq!(fr_targets, dg_targets, "target parity");
    for required in ["wasm32-wasip2", "x86_64-unknown-linux-musl"] {
        assert!(
            fr_targets.iter().any(|target| target == required),
            "the fr pin carries the {required} target"
        );
    }
}

/// 22c binding: the workspace lint tables match the dougong reference
/// exactly (alignment) and no crate-level lint relaxation or global
/// allow attribute exists anywhere (rejection).
#[test]
fn workspace_lints_match_dougong_without_relaxation() {
    let fr_text = std::fs::read_to_string(workspace_root().join("Cargo.toml"))
        .expect("the workspace manifest is readable");
    let dg_text = std::fs::read_to_string(dougong_root().join("Cargo.toml"))
        .expect("the dougong manifest is readable");
    for section in ["workspace.lints.rust", "workspace.lints.clippy"] {
        let fr_table = toml_table(&fr_text, section);
        let dg_table = toml_table(&dg_text, section);
        assert_eq!(
            fr_table, dg_table,
            "the {section} table drifts from the dougong reference"
        );
    }
    let mut global_allows = Vec::new();
    for path in rust_sources() {
        let text = std::fs::read_to_string(&path).expect("source readable");
        let manifest = path.to_string_lossy().replace('\\', "/");
        if manifest.ends_with("/src/lib.rs") || manifest.ends_with("/src/main.rs") {
            for line in code_only(&text).lines() {
                let trimmed = line.trim_start();
                if trimmed.starts_with("#![allow(") {
                    global_allows.push(format!("{manifest}: {trimmed}"));
                }
            }
        }
    }
    let mut relaxed = Vec::new();
    for entry in std::fs::read_dir(workspace_root().join("crates")).expect("crates readable") {
        let cargo = entry.expect("crate entry").path().join("Cargo.toml");
        let text = std::fs::read_to_string(&cargo).expect("crate manifest readable");
        for (key, value) in toml_table(&text, "lints") {
            if value.contains("\"allow\"") || value.contains("allow ") {
                relaxed.push(format!("{}: {key} = {value}", cargo.display()));
            }
        }
    }
    assert!(global_allows.is_empty(), "global allows: {global_allows:?}");
    assert!(
        relaxed.is_empty(),
        "crate-level lint relaxations: {relaxed:?}"
    );
}

/// 22c binding: every config-rail key declared through the fr-schema
/// property helpers stays kebab-case. The scan covers the declaration
/// face (before the test module): the wire-schema vocabulary of
/// `json_stream.rs`/`schema.rs`/`dump.rs` and the camelCase-rejection
/// fixtures are outside the rail-key declaration face.
#[test]
fn schema_keys_stay_kebab_case() {
    let registry =
        std::fs::read_to_string(workspace_root().join("crates/fr-schema/src/registry.rs"))
            .expect("the registry source is readable");
    let decl_face = registry
        .split("#[cfg(test)]")
        .next()
        .expect("the declaration face precedes the test module");
    let mut hits = Vec::new();
    for helper in [
        "optional_string_property",
        "string_property",
        "integer_property",
        "number_property",
        "boolean_property",
    ] {
        let mut rest = decl_face;
        while let Some(at) = rest.find(helper) {
            let before_ok = rest
                .as_bytes()
                .get(at.wrapping_sub(1))
                .is_none_or(|byte| !byte.is_ascii_alphanumeric() && *byte != b'_');
            if before_ok
                && let Some(literal) = first_string_argument(&rest[at + helper.len()..])
                && is_camel_ident(&literal)
            {
                hits.push(format!("{helper}: {literal}"));
            }
            rest = &rest[at + helper.len()..];
        }
    }
    assert!(hits.is_empty(), "camelCase rail keys: {hits:?}");
}

/// The first `"..."` literal after an opening `(` (whitespace-skipping),
/// or `None` when the next non-space byte is not a quote.
fn first_string_argument(after_name: &str) -> Option<String> {
    let open = after_name.find('(')?;
    let tail = &after_name[open + 1..];
    let trimmed = tail.trim_start();
    let body = trimmed.strip_prefix('"')?;
    let end = body.find('"')?;
    Some(body[..end].to_owned())
}

/// 22c binding: no live-code identifier across the exempted tree is
/// camelCase (the wire layer, generated artifacts, and the Win32 FFI
/// mirrors carry the frozen exemptions).
#[test]
fn sources_contain_no_camel_case_identifiers() {
    let mut hits = Vec::new();
    for path in rust_sources() {
        let text = std::fs::read_to_string(&path).expect("source readable");
        for token in code_tokens(&code_only(&text)) {
            if is_camel_ident(&token) {
                hits.push(format!("{}: {token}", path.display()));
            }
        }
    }
    assert!(hits.is_empty(), "camelCase identifiers: {hits:?}");
}

/// The composed tool-catalog method number (`crates/fr-tools/src/service.rs`
/// `METHOD_LIST_ALL`); the host test reaches the tools service directly.
const TOOLS_LIST_ALL: u32 = 16;

/// Renders the tool catalog from the live headless composition.
fn render_tool_catalog(home: &Path) -> String {
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
        .expect("catalog runtime");
    runtime.block_on(async {
        let mut invocation = BootInvocation::new("headless", None, Vec::new());
        invocation.set_app_argv(vec!["--help".to_owned()]);
        let mut live = boot(&invocation, home, &EnvSnapshot::neutral())
            .await
            .expect("the headless assembly boots for the catalog");
        let invoker = live
            .ctx
            .require::<dougong::Invoker>("tools")
            .expect("the tools service resolves");
        let reply = invoker
            .call(TOOLS_LIST_ALL, b"{}".to_vec())
            .await
            .expect("the tools listing replies");
        let code = shutdown_tree(&mut live, 0).await;
        assert_eq!(code, 0, "the catalog boot shuts down cleanly");
        let listing: Value = serde_json::from_slice(&reply).expect("the listing is JSON");
        render_tool_markdown(&listing)
    })
}

/// Renders every listed tool's input surface as a Markdown catalog.
fn render_tool_markdown(listing: &Value) -> String {
    let mut out = String::from(
        "# Fly Rafter Tool Catalog\n\n\
         > Generated from the live headless composition (`tools` service \
         `METHOD_LIST_ALL`) by `generated_docs_replay_without_drift`. DO NOT EDIT.\n\
         >\n\
         > Regenerate with `FR_CATALOG_WRITE=1 cargo test -p fr --test \
         quality_scope_gates generated_docs_replay_without_drift`.\n\
         >\n\
         > Dormant plugin rows (`worktree`, `tool-worktree`) are not listed; a \
         deployment patch enables them (PRD 19.2 条 55/134).\n\n",
    );
    let schemas = listing["schemas"]
        .as_array()
        .expect("the listing carries tool schemas");
    write!(out, "Tools: {}.\n\n", schemas.len()).expect("catalog string");
    for schema in schemas {
        let name = schema["name"].as_str().expect("tool name");
        let description = schema["description"].as_str().unwrap_or("");
        write!(out, "## `{name}`\n\n{}\n\n", description.trim()).expect("catalog string");
        let mut rows: Vec<[String; 6]> = Vec::new();
        parameter_rows(&schema["parameters"], "", 2, &mut rows);
        if rows.is_empty() {
            out.push_str("该工具没有输入参数。\n\n");
        } else {
            out.push_str(
                "| 参数 | 类型 | 必填 | 默认 | 枚举 | 说明 |\n|---|---|---|---|---|---|\n",
            );
            for row in rows {
                writeln!(out, "| {} |", row.join(" | ")).expect("catalog string");
            }
            out.push('\n');
        }
        if let Some(output) = schema["output"].as_object() {
            let keys: Vec<&str> = output
                .get("properties")
                .and_then(Value::as_object)
                .map(|properties| properties.keys().map(String::as_str).collect())
                .unwrap_or_default();
            if keys.is_empty() {
                out.push_str("输出 schema：有。\n\n");
            } else {
                write!(out, "输出 schema 顶层键：{}。\n\n", keys.join(", "))
                    .expect("catalog string");
            }
        }
    }
    out.trim_end().to_owned() + "\n"
}

/// One flattened parameter row (dotted nested paths, two levels deep).
fn parameter_rows(schema: &Value, prefix: &str, depth: u32, rows: &mut Vec<[String; 6]>) {
    let Some(properties) = schema.get("properties").and_then(Value::as_object) else {
        return;
    };
    let required: Vec<&str> = schema
        .get("required")
        .and_then(Value::as_array)
        .map(|items| items.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    for (name, property) in properties {
        let path = if prefix.is_empty() {
            name.clone()
        } else {
            format!("{prefix}.{name}")
        };
        let default = property
            .get("default")
            .map_or_else(|| "—".to_owned(), json_cell);
        let enum_text = property.get("enum").and_then(Value::as_array).map_or_else(
            || "—".to_owned(),
            |items| items.iter().map(json_cell).collect::<Vec<_>>().join(", "),
        );
        rows.push([
            format!("`{path}`"),
            schema_type(property),
            if required.contains(&name.as_str()) {
                "是"
            } else {
                "否"
            }
            .to_owned(),
            default,
            cell_text(&enum_text),
            cell_text(
                property
                    .get("description")
                    .and_then(Value::as_str)
                    .unwrap_or(""),
            ),
        ]);
        if depth > 1 {
            parameter_rows(property, &path, depth - 1, rows);
        }
    }
}

/// A short type label for one schema node.
fn schema_type(schema: &Value) -> String {
    if let Some(reference) = schema.get("$ref").and_then(Value::as_str) {
        return reference.rsplit('/').next().unwrap_or("ref").to_owned();
    }
    if let Some(kind) = schema.get("type") {
        if let Some(text) = kind.as_str() {
            return text.to_owned();
        }
        if let Some(items) = kind.as_array() {
            return items
                .iter()
                .filter_map(Value::as_str)
                .collect::<Vec<_>>()
                .join(" 或 ");
        }
    }
    for key in ["anyOf", "oneOf"] {
        if let Some(branches) = schema.get(key).and_then(Value::as_array) {
            let mut variants: Vec<String> = branches.iter().map(schema_type).collect();
            variants.sort();
            variants.dedup();
            return variants.join(" 或 ");
        }
    }
    if schema.get("enum").is_some() {
        return "enum".to_owned();
    }
    if schema.get("additionalProperties").is_some() {
        return "object".to_owned();
    }
    "any".to_owned()
}

/// Renders one JSON scalar for a table cell.
fn json_cell(value: &Value) -> String {
    match value {
        Value::Null => "null".to_owned(),
        Value::Bool(flag) => flag.to_string(),
        Value::Number(number) => number.to_string(),
        Value::String(text) => cell_text(text),
        other => cell_text(&other.to_string()),
    }
}

/// Escapes one Markdown table cell.
fn cell_text(text: &str) -> String {
    text.replace('|', "\\|")
        .replace('\n', " ")
        .trim()
        .to_owned()
}

/// 22c binding: every generated document replays without drift. The
/// four native `--check` scripts compare in place; `extract-session-texts`
/// has no check face (it always rewrites), so the test snapshots the
/// file, runs the generator, and restores the snapshot before asserting
/// on the captured bytes.
#[test]
fn generated_docs_replay_without_drift() {
    let root = workspace_root();
    let dsh = dsh_source();
    let write_catalog = std::env::var("FR_CATALOG_WRITE").ok().as_deref() == Some("1");
    if write_catalog {
        let status = Command::new("python3")
            .arg(root.join("scripts/source/sync-from-dsh.py"))
            .arg("config-catalog")
            .current_dir(&root)
            .status()
            .expect("python3 is available to run the config catalog generator");
        assert!(status.success(), "sync-from-dsh.py config-catalog failed");
    }
    for command in CHECK_COMMANDS {
        let status = Command::new("python3")
            .arg(root.join("scripts/source/sync-from-dsh.py"))
            .arg(command)
            .arg("--check")
            .env("FR_DSH_SOURCE", &dsh)
            .current_dir(&root)
            .status()
            .expect("python3 is available to run the source sync script");
        assert!(
            status.success(),
            "scripts/source/sync-from-dsh.py {command} --check reported drift"
        );
    }
    let target = root.join("crates/fr-session/src/closer_text.rs");
    let original = std::fs::read(&target).expect("closer_text.rs readable");
    let guard = RestoreOnDrop {
        path: &target,
        bytes: original.clone(),
    };
    let status = Command::new("python3")
        .arg(root.join("scripts/source/sync-from-dsh.py"))
        .arg("session-texts")
        .env("FR_DSH_SOURCE", &dsh)
        .current_dir(&root)
        .status()
        .expect("python3 runs sync-from-dsh.py session-texts");
    let regenerated = std::fs::read(&target).expect("closer_text.rs reread");
    drop(guard);
    assert!(
        status.success(),
        "sync-from-dsh.py session-texts failed against the pinned dsh sources"
    );
    assert_eq!(
        original, regenerated,
        "closer_text.rs drifted from repair.ts; rerun scripts/source/sync-from-dsh.py session-texts"
    );
    let _gate = home_gate();
    let home = TempHome::new("catalog");
    let rendered = render_tool_catalog(home.path());
    let catalog = root.join("doc/catalog/tool-catalog.md");
    if write_catalog {
        std::fs::write(&catalog, &rendered).expect("tool catalog written");
    } else {
        let current = std::fs::read_to_string(&catalog).expect("tool catalog readable");
        assert_eq!(
            current, rendered,
            "tool catalog drifted from the live composition; rerun with FR_CATALOG_WRITE=1"
        );
    }
}

/// 22c binding: `ctx.get(` never appears in live code (the unified
/// `ctx.require` consumption rule; comment and `!!js` citation strings
/// are blanked by the lexer).
#[test]
fn ctx_get_is_never_consumed() {
    let mut hits = Vec::new();
    for path in rust_sources() {
        let text = std::fs::read_to_string(&path).expect("source readable");
        if code_only(&text).contains("ctx.get(") {
            hits.push(path.display().to_string());
        }
    }
    assert!(
        hits.is_empty(),
        "ctx.get consumption in live code: {hits:?}"
    );
}

/// 22c binding: no crate manifest depends on an entry crate (the PRD 4.5
/// dependency direction; the `fr` host resolves entries as dylib
/// artifacts, never as library dependencies).
#[test]
fn no_crate_depends_on_the_entry_crates() {
    let crates = workspace_root().join("crates");
    let mut violators = Vec::new();
    for entry in std::fs::read_dir(&crates).expect("crates readable") {
        let cargo = entry.expect("crate entry").path().join("Cargo.toml");
        let text = std::fs::read_to_string(&cargo).expect("crate manifest readable");
        let keys = dependency_keys(&text);
        for forbidden in ENTRY_CRATES {
            if keys.contains(*forbidden) {
                violators.push(format!("{} depends on {forbidden}", cargo.display()));
            }
        }
    }
    assert!(
        violators.is_empty(),
        "entry-crate dependencies: {violators:?}"
    );
}

fn read_source_tree(entry: &Path, dir: &Path, exclude_tests: bool) -> String {
    let mut text = std::fs::read_to_string(entry)
        .unwrap_or_else(|error| panic!("{}: {error}", entry.display()));
    if let Ok(entries) = std::fs::read_dir(dir) {
        let mut parts: Vec<_> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.path())
            .filter(|path| {
                path.extension().is_some_and(|ext| ext == "rs")
                    && (!exclude_tests || path.file_name().is_some_and(|name| name != "tests.rs"))
            })
            .collect();
        parts.sort();
        for part in parts {
            text.push('\n');
            text.push_str(
                &std::fs::read_to_string(&part)
                    .unwrap_or_else(|error| panic!("{}: {error}", part.display())),
            );
        }
    }
    text
}

fn read_wire_services_source(root: &Path) -> String {
    read_source_tree(
        &root.join("crates/fr-wire/src/services.rs"),
        &root.join("crates/fr-wire/src/services"),
        false,
    )
}

fn read_builtin_shell_source(root: &Path) -> String {
    read_source_tree(
        &root.join("crates/fr-tools-builtin/src/plugin_shell.rs"),
        &root.join("crates/fr-tools-builtin/src/plugin_shell"),
        true,
    )
}

/// 22c binding: the service-seam roster matches PRD 4.4 verbatim. The
/// fr-wire const values are bidirectionally pinned against the frozen
/// M1 extension set, the guard seams carry their own consts, the
/// tool-carried seams (web/lsp/goals) keep their baked carriers, the
/// exclusion set stays empty since decision 50 (session-title is a real
/// seam now), and every rostered event name appears verbatim in the tree.
#[test]
fn service_seams_and_events_match_the_prd_44_roster() {
    let root = workspace_root();
    let wire_text = read_wire_services_source(&root);
    let wire_values = service_name_consts(&wire_text);
    let mut frozen: Vec<String> = FR_WIRE_SERVICE_NAMES
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    frozen.sort_unstable();
    assert_eq!(
        wire_values, frozen,
        "the fr-wire service const set drifts from the frozen extension roster"
    );
    let mut all_seams: BTreeSet<String> = FR_WIRE_SERVICE_NAMES
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    for guard_crate in ["fr-guard-timeout", "fr-guard-repeat-reminder"] {
        let shell = std::fs::read_to_string(
            root.join("crates")
                .join(guard_crate)
                .join("src/plugin_shell.rs"),
        )
        .expect("guard shell readable");
        let values = service_name_consts(&shell);
        assert_eq!(values.len(), 1, "{guard_crate} declares exactly one seam");
        all_seams.insert(values[0].clone());
    }
    let mut missing = Vec::new();
    for name in PRD_44_SEAM_NAMES {
        if PRD_44_EXCLUDED_SEAMS.contains(name) {
            assert!(
                !all_seams.contains(*name),
                "the excluded seam {name} must not be provided"
            );
            continue;
        }
        if PRD_44_TOOL_CARRIED_SEAMS.contains(name) {
            continue;
        }
        if !all_seams.contains(*name) {
            missing.push(name);
        }
    }
    assert!(
        missing.is_empty(),
        "4.4 seams missing from the tree: {missing:?}"
    );
    let builtin = read_builtin_shell_source(&root);
    for carrier in [
        "\"web_search\"",
        "\"web_fetch\"",
        "\"create_goal\"",
        "\"get_goal\"",
        "\"update_goal\"",
    ] {
        assert!(
            builtin.contains(carrier),
            "the {carrier} carrier stays in the builtin shell"
        );
    }
    // Decision 50 revoked ruling 6A: the headless bundle now carries the
    // two session-title rows (the golden bundle read pins them).
    let headless_bundle =
        std::fs::read_to_string(root.join("crates/fr-config/src/bundles/headless/fr.patch.yml"))
            .expect("headless bundle readable");
    assert!(
        headless_bundle.contains("- id: session-title\n")
            && headless_bundle.contains("- id: session-title-llm\n"),
        "the headless bundle carries both session-title rows (decision 50)"
    );
    let mut missing_events = Vec::new();
    let sources = all_source_texts();
    for event in PRD_44_EVENT_NAMES {
        if !sources.iter().any(|text| text.contains(event)) {
            missing_events.push(event);
        }
    }
    assert!(
        missing_events.is_empty(),
        "4.4 events missing from the tree: {missing_events:?}"
    );
}

/// Collects the values of every `pub const SERVICE_NAME` in a source
/// text (hand-rolled; the declaration shape is frozen).
fn service_name_consts(text: &str) -> Vec<String> {
    // One service may carry several method bands under one name (the
    // W4-c browser band reuses the `terminals` name), so the set
    // deduplicates.
    let seen: std::collections::BTreeSet<String> = text
        .lines()
        .filter_map(|line| {
            let line = line.trim();
            let rest = line.strip_prefix("pub const SERVICE_NAME: &str = \"")?;
            let value = rest.strip_suffix("\";")?;
            Some(value.to_owned())
        })
        .collect();
    seen.into_iter().collect()
}

/// The raw text of every non-exempt Rust source (event presence scans
/// read raw bytes; the wire layer stays in scope for events).
fn all_source_texts() -> Vec<String> {
    let mut out = Vec::new();
    let crates = workspace_root().join("crates");
    for entry in std::fs::read_dir(&crates).expect("crates readable") {
        let src = entry.expect("crate entry").path().join("src");
        if src.is_dir() {
            let mut files = Vec::new();
            collect_rs_inclusive(&src, &mut files);
            for path in files {
                out.push(std::fs::read_to_string(&path).expect("source readable"));
            }
        }
    }
    out
}

/// Like [`collect_rs`] without the naming exemptions (event names also
/// live in `fr-wire` and the generated-adjacent shells).
fn collect_rs_inclusive(dir: &Path, out: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).expect("source directory readable") {
        let path = entry.expect("source entry").path();
        if path.is_dir() {
            collect_rs_inclusive(&path, out);
        } else if path.extension().is_some_and(|ext| ext == "rs") {
            out.push(path);
        }
    }
}

/// 22c binding: the compiled headless composition excludes every PRD
/// 19.1 name (exact assembly-name match plus an exact-string walk of
/// the whole compiled document, so `present` can never hide inside a
/// `presentCall` endpoint key).
#[test]
fn assembly_excludes_the_prd_191_items() {
    let _gate = home_gate();
    let home = TempHome::new("scope");
    let ctx = EvalContext::process(true);
    let stage = compile_stage(
        &BootInvocation::new("headless", None, Vec::new()),
        home.path(),
        &ctx,
        &fr_config::EnvSnapshot::neutral(),
    )
    .expect("the headless composition compiles");
    let mut hits = Vec::new();
    for spec in &stage.config.plugins {
        if PRD_191_EXCLUDED_NAMES.contains(&spec.name.as_str()) {
            hits.push(format!("plugin row {}", spec.name));
        }
        if let Some(isolate) = &spec.isolate
            && PRD_191_EXCLUDED_NAMES.contains(&isolate.as_str())
        {
            hits.push(format!("slot {} isolate {isolate}", spec.name));
        }
        let mut strings = Vec::new();
        collect_json_strings(&spec.config, &mut strings);
        for value in strings {
            if PRD_191_EXCLUDED_NAMES.contains(&value.as_str()) {
                hits.push(format!("slot {} config string {value}", spec.name));
            }
        }
    }
    assert!(
        hits.is_empty(),
        "excluded 19.1 names in the assembly: {hits:?}"
    );
}

fn collect_json_strings(value: &Value, out: &mut Vec<String>) {
    match value {
        Value::Object(map) => {
            for (key, item) in map {
                out.push(key.clone());
                collect_json_strings(item, out);
            }
        }
        Value::Array(items) => {
            for item in items {
                collect_json_strings(item, out);
            }
        }
        Value::String(item) => out.push(item.clone()),
        _ => {}
    }
}

/// 22c binding: PRD 19.2 exists and every recorded deviation carries a
/// date or a ruling citation (the record-before-implement gate).
#[test]
fn deviations_are_recorded_with_date_or_ruling() {
    let prd = std::fs::read_to_string(workspace_root().join("doc/prd.md")).expect("PRD readable");
    let mut lines = prd.lines().enumerate();
    let mut section: Option<usize> = None;
    let mut body: Vec<&str> = Vec::new();
    while let Some((index, line)) = lines.next() {
        if line.starts_with("### 19.2") || line.starts_with("## 19.2") {
            section = Some(index);
            for (_, next) in lines.by_ref() {
                if next.starts_with("### ") || next.starts_with("## ") {
                    break;
                }
                body.push(next);
            }
            break;
        }
    }
    assert!(section.is_some(), "the PRD 19.2 deviation section exists");
    let mut items: Vec<String> = Vec::new();
    for line in body {
        let trimmed = line.trim_start();
        if trimmed.chars().next().is_some_and(|ch| ch.is_ascii_digit()) && trimmed.contains('.') {
            items.push(trimmed.to_owned());
        } else if let Some(last) = items.last_mut() {
            last.push(' ');
            last.push_str(trimmed);
        }
    }
    assert!(!items.is_empty(), "19.2 records at least one deviation");
    let undocumented: Vec<&str> = items
        .iter()
        .map(String::as_str)
        .filter(|item| {
            let has_date =
                item.contains("2026-") || item.contains("2025-") || item.contains("2024-");
            let has_ruling = item.contains("决策")
                || item.contains("裁决")
                || item.contains("用户裁决")
                || item
                    .as_bytes()
                    .windows(2)
                    .any(|pair| pair[0] == b'Q' && pair[1].is_ascii_digit());
            !(has_date || has_ruling)
        })
        .collect();
    assert!(
        undocumented.is_empty(),
        "deviations without a date or ruling citation: {undocumented:?}"
    );
}

/// 22c binding: the dsh reference is pinned at v0.2.1-rc.2 and the PRD
/// records the same anchor.
#[test]
fn dsh_reference_pins_the_recorded_version() {
    let dsh = dsh_source();
    let package = std::fs::read_to_string(Path::new(&dsh).join("package.json"))
        .expect("the dsh package.json is readable");
    let version = package
        .lines()
        .find_map(|line| {
            let (key, value) = line.split_once(':')?;
            (key.trim() == "\"version\"").then(|| {
                value
                    .trim()
                    .trim_end_matches(',')
                    .trim_matches('"')
                    .to_owned()
            })
        })
        .expect("a version field in package.json");
    assert_eq!(version, "0.2.1-rc.2", "the dsh reference version pin");
    let prd = std::fs::read_to_string(workspace_root().join("doc/prd.md")).expect("PRD readable");
    assert!(
        prd.contains("0.2.1-rc.2"),
        "the PRD records the v0.2.1-rc.2 anchor"
    );
}

/// The delivery boundary (PRD 19.1 item 14): the repository ships the
/// SDK protocol server only — no official client SDK and no Python SDK
/// artifacts exist anywhere in the workspace.
#[test]
fn no_official_client_sdk_artifacts_exist() {
    let manifest = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
    let crates_dir = &manifest.join("../../crates");
    for entry in std::fs::read_dir(crates_dir).expect("the crates root lists") {
        let path = entry.expect("crate entry").path();
        let name = path
            .file_name()
            .and_then(std::ffi::OsStr::to_str)
            .expect("crate directory name")
            .to_owned();
        assert!(
            !name.contains("sdk-client")
                && !name.contains("sdk_client")
                && !name.contains("python"),
            "a client SDK artifact appeared: {name}"
        );
        let src = path.join("src");
        if src.is_dir() {
            for file in walk_rs_files(&src) {
                let text = std::fs::read_to_string(&file).unwrap_or_default();
                assert!(
                    !text.contains("language='python'") && !text.contains("#!/usr/bin/env python"),
                    "a Python SDK artifact appeared in {}",
                    file.display()
                );
            }
        }
    }
}

/// Walks the `.rs` files under one source root (bounded: the workspace's
/// own sources, no symlink following).
fn walk_rs_files(root: &std::path::Path) -> Vec<std::path::PathBuf> {
    let mut files = Vec::new();
    let mut stack = vec![root.to_path_buf()];
    while let Some(dir) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.extension().is_some_and(|ext| ext == "rs") {
                files.push(path);
            }
        }
    }
    files
}

/// The verbatim session-title rows block the two enabled bundles carry
/// (the dsh base row values and the three dsh comment lines included).
const SESSION_TITLE_ROWS: &str = concat!(
    "    - id: session-title\n",
    "      name: fr-session-title\n",
    "      config:\n",
    "        fallback-max-words: 5\n",
    "        fallback-max-bytes: 40\n",
    "        max-title-bytes: 80\n",
    "    - id: session-title-llm\n",
    "      name: fr-session-title-first-prompt-llm\n",
    "      config:\n",
    "        target-words: 5\n",
    "        target-cjk-characters: 10\n",
    "        max-input-bytes: 4096\n",
    "        # A ceiling against runaway output, not a length target: the prompt\n",
    "        # keeps titles short, while reasoning a model cannot switch off also\n",
    "        # counts as output. Stays within common model output limits.\n",
    "        max-output-tokens: 4096\n",
    "        timeout-ms: 60000\n",
);

fn bundle_source(entry: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("the workspace root");
    std::fs::read_to_string(
        root.join("crates/fr-config/src/bundles")
            .join(entry)
            .join("fr.patch.yml"),
    )
    .expect("bundle source readable")
}

// The headless and tui default assemblies carry both session-title rows
// enabled with the dsh values verbatim (decision 50).
#[test]
fn session_title_rows_enable_on_headless_and_tui_bundles() {
    for entry in ["headless", "tui"] {
        let bundle = bundle_source(entry);
        assert!(
            bundle.contains(SESSION_TITLE_ROWS),
            "the {entry} bundle carries the enabled session-title rows verbatim"
        );
        let rows_start = bundle
            .find("- id: session-title\n")
            .expect("the session-title rows");
        let rows_end = bundle.find("- id: agent-loop\n").expect("the next row");
        let rows = &bundle[rows_start..rows_end];
        assert!(
            !rows.contains("disabled"),
            "no session-title row is disabled on {entry}"
        );
    }
}

// The sdk and acp assemblies keep the service row enabled and disable
// only the title-llm row (the dsh sdk-app/acp-app patches disable the
// LLM row alone: fallback titles still work without a provider route).
#[test]
fn sdk_acp_bundles_disable_only_the_title_llm_row() {
    for entry in ["sdk", "acp"] {
        let bundle = bundle_source(entry);
        assert!(
            bundle.contains(SESSION_TITLE_ROWS),
            "the {entry} bundle carries the enabled session-title rows verbatim"
        );
        assert!(
            bundle.contains("\n- id: session-title-llm\n  disabled: true\n"),
            "the {entry} bundle disables the title-llm row at the top level"
        );
        assert!(
            !bundle.contains("- id: session-title\n      disabled")
                && !bundle.contains("- id: session-title\n  disabled"),
            "the {entry} bundle keeps the session-title service row enabled"
        );
    }
}

/// A typo'd override id warns and skips on the boot path too, not just on the
/// dump path: the operator must see why their patch did not take effect.
#[test]
fn boot_surfaces_composition_warnings() {
    let _gate = home_gate();
    let home = TempHome::new("compose-warn");
    // A `--patch` overlay naming an id the composition does not carry.
    let overlay = home.path().join("typo.yml");
    std::fs::write(
        &overlay,
        "- id: llm-primry\n  config:\n    model: never-applied\n",
    )
    .expect("the overlay is written");
    let ctx = EvalContext::process(true);
    let stage = compile_stage(
        &BootInvocation::new("headless", None, vec![overlay]),
        home.path(),
        &ctx,
        &EnvSnapshot::neutral(),
    )
    .expect("the composition still compiles");
    assert!(
        stage
            .compose_warnings
            .iter()
            .any(|warning| warning.contains("llm-primry") && warning.contains("not found")),
        "an unmatched id must warn: {:?}",
        stage.compose_warnings
    );
}

/// The control: a composition with no overlays carries no warnings, so the
/// assertion above is not tautological.
#[test]
fn a_clean_composition_carries_no_warnings() {
    let _gate = home_gate();
    let home = TempHome::new("compose-clean");
    let ctx = EvalContext::process(true);
    let stage = compile_stage(
        &BootInvocation::new("headless", None, Vec::new()),
        home.path(),
        &ctx,
        &EnvSnapshot::neutral(),
    )
    .expect("the composition compiles");
    assert!(
        stage.compose_warnings.is_empty(),
        "a clean composition warns nothing: {:?}",
        stage.compose_warnings
    );
}

/// 19.2 entry 134/138: the hook bridge rows stay dormant in every shipped
/// bundle (deployment patches enable them), while the config catalog names
/// them in its dormant-row note.
#[test]
fn hook_bridge_rows_stay_dormant_in_the_shipped_bundles() {
    let root = workspace_root();
    for profile in ["headless", "tui", "acp", "sdk", "web"] {
        let path = root.join(format!(
            "crates/fr-config/src/bundles/{profile}/fr.patch.yml"
        ));
        let text = std::fs::read_to_string(&path).expect("bundle patch readable");
        for plugin in ["fr-hooks-claude-code", "fr-hooks-codex"] {
            assert!(
                !text.contains(plugin),
                "{profile} bundle must not compose {plugin} by default"
            );
        }
    }
    let catalog = std::fs::read_to_string(root.join("doc/catalog/config-catalog.md"))
        .expect("config catalog readable");
    assert!(catalog.contains("hooks-claude-code"));
    assert!(catalog.contains("hooks-codex"));
}
