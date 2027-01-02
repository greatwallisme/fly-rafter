// Rust guideline compliant 2026-12-31
//! The `workspaceFiles.search` arm: workspace-relative name and path
//! discovery through ripgrep (the dsh 0.4 `searchWorkspace` port).
//!
//! The Host runs the configured ripgrep binary through the `subprocess`
//! service face (`FR_RIPGREP` pointer when set, else `rg` on `PATH`),
//! collects the NUL-separated listing under the entry cap (relisting
//! path-sorted when the unsorted pass was cut), infers ancestor
//! directories, sorts by depth then path, and caps the returned matches.

use std::collections::HashMap;
use std::time::{Duration, Instant};

use fr_wire::services::fs as fs_wire;
use fr_wire::services::subprocess as subprocess_wire;
use serde_json::{Value, json};

use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

use super::{
    bad_request, fs_target, resolve_location_path, resolve_scope, target_value, transport,
};

/// The default cap on returned matches (the dsh `search.maxResults`).
const SEARCH_MAX_RESULTS: usize = 512;
/// The default cap on files considered from rg output (the dsh
/// `search.maxEntries`).
const SEARCH_MAX_ENTRIES: usize = 100_000;
/// Process termination grace in milliseconds (the dsh `search.graceMs`).
const SEARCH_GRACE_MS: f64 = 3_000.0;
/// Search deadline in milliseconds (the dsh `search.timeoutMs`).
const SEARCH_TIMEOUT_MS: u64 = 30_000;
/// Retained stderr diagnostic cap in bytes (the dsh `search.stderrMaxBytes`).
const SEARCH_STDERR_MAX_BYTES: u64 = 65_536;
/// The in-memory stdout retention cap for one `rg --files` listing.
///
/// dsh pipes and streams rg stdout without a total cap; fr's `subprocess`
/// wire exposes collected streams with a tail-retention window only. The
/// read loop consumes and advances the offset after every slice, so the
/// unread backlog stays far below this cap; crossing it is a defensive
/// search failure instead of silently parsing a slid window.
const SEARCH_STDOUT_MAX_BYTES: u64 = 64 * 1024 * 1024;
/// The raw stdout bytes one `waitOutput` reply may carry. The subprocess
/// wire reply rides the host's 16 MiB single-reply ceiling (JSON escaping
/// and lossy UTF-8 decoding inflate the text), so the loop pages in 512 KiB
/// slices instead of asking for the whole unread backlog.
const SEARCH_REPLY_SLICE_BYTES: u64 = 512 * 1024;
/// The subprocess wait slice (the fr search-core kill-carrier judgment: the
/// instance lock frees between slices).
const WAIT_SLICE_MS: u32 = 200;
/// Termination cleanup budget after `terminate`: the 3000 ms grace plus
/// 2000 ms headroom for the ladder and collected-pipe drain.
const CLEANUP_BUDGET_MS: u64 = 5_000;
/// VCS metadata never contributes files or inferred directories.
const VCS_NAMES: [&str; 6] = [".git", ".svn", ".hg", ".bzr", ".jj", ".sl"];

/// The budgets on one search (the dsh `SearchLimits`).
#[derive(Debug, Clone, Copy)]
pub(super) struct SearchLimits {
    /// Cap on returned matches.
    pub(super) max_results: usize,
    /// Cap on listed files considered.
    pub(super) max_entries: usize,
    /// Search deadline in milliseconds.
    pub(super) timeout_ms: u64,
    /// Retained stderr byte cap.
    pub(super) stderr_max_bytes: u64,
}

impl Default for SearchLimits {
    fn default() -> Self {
        Self {
            max_results: SEARCH_MAX_RESULTS,
            max_entries: SEARCH_MAX_ENTRIES,
            timeout_ms: SEARCH_TIMEOUT_MS,
            stderr_max_bytes: SEARCH_STDERR_MAX_BYTES,
        }
    }
}

/// One validated search request over one canonical directory (the dsh
/// `SearchSpec` without the default budgets).
#[derive(Debug, Clone)]
pub(super) struct SearchSpec {
    /// Canonical searched directory in the subprocess execution world.
    pub(super) cwd: String,
    /// Trimmed non-empty query.
    pub(super) query: String,
    /// Literal exclusions (name at any depth, or exact relative path when
    /// containing `/`).
    pub(super) excluded_paths: Vec<String>,
    /// Whether hidden files and directories may participate.
    pub(super) include_hidden: bool,
    /// Whether native ripgrep ignore rules apply.
    pub(super) respect_gitignore: bool,
}

/// One matched entry (the dsh `WorkspaceFileSearchMatch`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub(super) struct SearchMatch {
    /// `/`-joined path relative to the searched directory.
    pub(super) path: String,
    /// `file` or `directory` (inferred ancestors are directories).
    pub(super) kind: &'static str,
}

/// One search's answer (the dsh `WorkspaceFileSearchResult`).
#[derive(Debug)]
struct SearchOutput {
    matches: Vec<SearchMatch>,
    truncated: bool,
    incomplete: bool,
}

/// A `workspace-file/search-failed` refusal message.
#[derive(Debug)]
struct SearchFailure {
    message: String,
}

/// One listing scan's result before final match selection.
struct Listing {
    exit_code: Option<i64>,
    stopped: bool,
    collector: Collector,
}

/// One listing read's outcome.
enum CollectOutcome {
    /// The entry cap cut the listing.
    Stopped(Collector),
    /// stdout closed (the process exited or its pipe drained).
    Sealed(Collector),
}

/// The exit facts of one settled ripgrep process.
struct OutcomeFacts {
    exit_code: Option<i64>,
    signal: Option<String>,
}

/// The parsed wire request (the query already trimmed).
struct ParsedRequest {
    query: String,
    excluded_paths: Vec<String>,
    include_hidden: bool,
    respect_gitignore: bool,
}

/// Dispatches one `workspaceFiles.search` call.
#[must_use]
pub(super) fn search(services: &dyn Services, args: &Value) -> RpcResult {
    search_with_limits(services, args, SearchLimits::default())
}

/// Dispatches one `workspaceFiles.search` call under explicit budgets (the
/// production arm uses the dsh defaults; tests pin small caps).
pub(super) fn search_with_limits(
    services: &dyn Services,
    args: &Value,
    limits: SearchLimits,
) -> RpcResult {
    let request = match parse_request(args) {
        Ok(request) => request,
        Err(result) => return result,
    };
    let scope = match resolve_scope(services, args) {
        Ok(scope) => scope,
        Err(result) => return result,
    };
    let root = match fs_target(services, &scope) {
        Ok(root) => root,
        Err(result) => return result,
    };
    let path = match resolve_location_path(args) {
        Ok(path) => path,
        Err(result) => return result,
    };
    let target = match fs_target(services, &path) {
        Ok(target) => target,
        Err(result) => return result,
    };
    // The confine gate: the resolved target must sit inside the resolved
    // scope (the dsh `contains` check; the escape answer is
    // `workspace-file/outside-workspace` with the request path).
    match services.call(
        fs_wire::SERVICE_NAME,
        fs_wire::METHOD_CONTAINS,
        &json!({
            "parent": target_value(&root),
            "child": target_value(&target),
        }),
    ) {
        Ok(reply) => {
            if reply.get("contained").and_then(Value::as_bool) != Some(true) {
                return RpcResult::failure(RpcError::new(
                    "workspace-file/outside-workspace",
                    format!("\"{path}\" is outside the workspace"),
                    json!({ "path": path }),
                ));
            }
        }
        Err(error) => return transport(error),
    }
    let info = match services.fs_stat(&target) {
        Ok(Ok(info)) => info,
        Ok(Err(code)) if code == "FS_NOT_FOUND" => {
            return RpcResult::failure(RpcError::new(
                "workspace-file/not-found",
                format!("no entry at \"{path}\""),
                json!({ "path": path }),
            ));
        }
        Ok(Err(code)) => {
            return RpcResult::failure(RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                code,
                json!({ "path": path }),
            ));
        }
        Err(error) => return transport(error),
    };
    if info.kind != "directory" {
        return RpcResult::failure(RpcError::new(
            "workspace-file/not-directory",
            format!("\"{path}\" is a {}", info.kind),
            json!({ "path": path, "kind": info.kind }),
        ));
    }
    let spec = SearchSpec {
        cwd: target.target_key,
        query: request.query,
        excluded_paths: request.excluded_paths,
        include_hidden: request.include_hidden,
        respect_gitignore: request.respect_gitignore,
    };
    match run_search(services, &spec, &limits) {
        Ok(output) => RpcResult::value(json!({
            "matches": output
                .matches
                .iter()
                .map(|entry| json!({ "path": entry.path, "type": entry.kind }))
                .collect::<Vec<_>>(),
            "truncated": output.truncated,
            "incomplete": output.incomplete,
        })),
        Err(failure) => RpcResult::failure(RpcError::new(
            "workspace-file/search-failed",
            failure.message,
            json!({}),
        )),
    }
}

/// Parses and validates the wire request (the dsh `select` schema fields).
///
/// # Errors
///
/// The `gateway/bad-request` result for a missing or mistyped field, or a
/// blank query.
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn parse_request(args: &Value) -> Result<ParsedRequest, RpcResult> {
    let request = args
        .get("request")
        .and_then(Value::as_object)
        .ok_or_else(|| bad_request("request must be an object"))?;
    let query = request
        .get("query")
        .and_then(Value::as_str)
        .ok_or_else(|| bad_request("request.query must be a string"))?;
    let excluded_paths = request
        .get("excludedPaths")
        .and_then(Value::as_array)
        .ok_or_else(|| bad_request("request.excludedPaths must be an array of strings"))?
        .iter()
        .map(|value| {
            value
                .as_str()
                .map(str::to_owned)
                .ok_or_else(|| bad_request("request.excludedPaths must be an array of strings"))
        })
        .collect::<Result<Vec<_>, _>>()?;
    let include_hidden = request
        .get("includeHidden")
        .and_then(Value::as_bool)
        .ok_or_else(|| bad_request("request.includeHidden must be a boolean"))?;
    let respect_gitignore = request
        .get("respectGitignore")
        .and_then(Value::as_bool)
        .ok_or_else(|| bad_request("request.respectGitignore must be a boolean"))?;
    let query = js_trim(query);
    if query.is_empty() {
        return Err(bad_request("query must not be blank"));
    }
    Ok(ParsedRequest {
        query: query.to_owned(),
        excluded_paths,
        include_hidden,
        respect_gitignore,
    })
}

/// Strips the ECMAScript whitespace set (Rust `char::is_whitespace` plus
/// the BOM that `String.prototype.trim` removes).
fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_space)
}

/// Whether one character belongs to the ECMAScript `\s` / trim set: TAB,
/// LF, VT, FF, CR, any Unicode `Zs` separator, and the BOM (U+0085 is not
/// in the ECMAScript set even though Unicode counts it as whitespace).
const fn is_js_space(ch: char) -> bool {
    matches!(
        ch,
        '\u{0009}'
            | '\u{000a}'
            | '\u{000b}'
            | '\u{000c}'
            | '\u{000d}'
            | '\u{0020}'
            | '\u{00a0}'
            | '\u{1680}'
            | '\u{2000}'
            ..='\u{200a}'
                | '\u{2028}'
                | '\u{2029}'
                | '\u{202f}'
                | '\u{205f}'
                | '\u{3000}'
                | '\u{feff}'
    )
}

/// Runs one search under the configured deadline (the dsh `runListings`:
/// scan unsorted, relist path-sorted only when the first listing was cut).
fn run_search(
    services: &dyn Services,
    spec: &SearchSpec,
    limits: &SearchLimits,
) -> Result<SearchOutput, SearchFailure> {
    let deadline = Instant::now() + Duration::from_millis(limits.timeout_ms);
    let rg_path = resolve_ripgrep(services).map_err(|cause| {
        if fr_wire::outbound::is_inactive_dependency(&cause) {
            search_failed("Workspace file search requires a subprocess provider")
        } else {
            launch_failure(&cause)
        }
    })?;
    let mut listing = scan_listing(services, spec, limits, &rg_path, false, deadline)?;
    if listing.stopped {
        listing = scan_listing(services, spec, limits, &rg_path, true, deadline)?;
    }
    let incomplete = listing.stopped || listing.exit_code == Some(2);
    let (matches, truncated) = listing.collector.finish();
    Ok(SearchOutput {
        matches,
        truncated,
        incomplete,
    })
}

/// Resolves the ripgrep executable (the fr packaging judgment: a non-blank
/// `FR_RIPGREP` pointer, fail-closed when the set value is blank or not
/// Unicode; bare `rg` PATH resolution otherwise).
fn resolve_ripgrep(services: &dyn Services) -> Result<String, String> {
    let command = match fr_config::process::var_os("FR_RIPGREP") {
        Some(value) => {
            let text = value
                .to_str()
                .ok_or_else(|| "FR_RIPGREP is not valid Unicode".to_owned())?;
            if text.trim().is_empty() {
                return Err("FR_RIPGREP must not be blank".to_owned());
            }
            text.to_owned()
        }
        None => "rg".to_owned(),
    };
    let reply = services.call(
        subprocess_wire::SERVICE_NAME,
        subprocess_wire::METHOD_RESOLVE_EXECUTABLE,
        &json!({ "command": command }),
    )?;
    reply
        .get("path")
        .and_then(Value::as_str)
        .filter(|path| !path.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| "subprocess resolveExecutable reply lacks path".to_owned())
}

/// Runs one listing scan: spawn, stream the NUL-separated paths, enforce the
/// entry cap, and classify the exit facts.
fn scan_listing(
    services: &dyn Services,
    spec: &SearchSpec,
    limits: &SearchLimits,
    rg_path: &str,
    sorted: bool,
    deadline: Instant,
) -> Result<Listing, SearchFailure> {
    if Instant::now() >= deadline {
        return Err(timeout_failure());
    }
    let handle = spawn_ripgrep(services, spec, limits, rg_path, sorted)?;
    match collect_listing(services, spec, limits, &handle, deadline) {
        Err(failure) => {
            stop_and_reap(services, &handle);
            Err(failure)
        }
        Ok(CollectOutcome::Stopped(collector)) => {
            stop_and_reap(services, &handle);
            Ok(Listing {
                exit_code: None,
                stopped: true,
                collector,
            })
        }
        Ok(CollectOutcome::Sealed(collector)) => {
            let outcome = match await_settled(services, &handle, deadline) {
                Ok(outcome) => outcome,
                Err(failure) => {
                    stop_and_reap(services, &handle);
                    return Err(failure);
                }
            };
            if outcome.signal.is_some() || !matches!(outcome.exit_code, Some(0..=2)) {
                let stderr = collected_text(services, &handle, "stderr");
                dispose(services, &handle);
                return Err(exit_failure(
                    outcome.exit_code,
                    outcome.signal.as_deref(),
                    stderr.trim(),
                ));
            }
            dispose(services, &handle);
            Ok(Listing {
                exit_code: outcome.exit_code,
                stopped: false,
                collector,
            })
        }
    }
}

/// Spawns one ripgrep listing through the `subprocess` face.
fn spawn_ripgrep(
    services: &dyn Services,
    spec: &SearchSpec,
    limits: &SearchLimits,
    rg_path: &str,
    sorted: bool,
) -> Result<String, SearchFailure> {
    let mut argv = vec![rg_path.to_owned(), "--no-config".to_owned()];
    argv.extend(search_argv(spec, sorted));
    let payload = json!({
        "argv": argv,
        "cwd": spec.cwd.as_str(),
        "stdio": {
            "stdin": "ignore",
            "stdout": { "max_bytes": SEARCH_STDOUT_MAX_BYTES },
            "stderr": { "max_bytes": limits.stderr_max_bytes },
        },
        "grace_ms": SEARCH_GRACE_MS,
    });
    let reply = services
        .call(
            subprocess_wire::SERVICE_NAME,
            subprocess_wire::METHOD_SPAWN,
            &payload,
        )
        .map_err(|error| launch_failure(&error))?;
    reply
        .get("handle")
        .and_then(Value::as_str)
        .filter(|handle| !handle.is_empty())
        .map(str::to_owned)
        .ok_or_else(|| launch_failure("subprocess spawn reply lacks handle"))
}

/// The ripgrep listing arguments one scan passes, unsorted or path-sorted
/// (the dsh `searchArgv`).
pub(super) fn search_argv(spec: &SearchSpec, sorted: bool) -> Vec<String> {
    let mut argv = vec!["--files".to_owned()];
    if sorted {
        argv.push("--sort=path".to_owned());
    }
    argv.push("--null".to_owned());
    argv.push("--path-separator=/".to_owned());
    if spec.include_hidden {
        argv.push("--hidden".to_owned());
    }
    if !spec.respect_gitignore {
        argv.push("--no-ignore".to_owned());
    }
    for path in VCS_NAMES
        .iter()
        .copied()
        .chain(spec.excluded_paths.iter().map(String::as_str))
    {
        argv.push(exclusion(path));
    }
    argv
}

/// Quotes a literal path as one ripgrep glob component (the dsh `exclusion`:
/// a value with `/` excludes the exact relative path, otherwise the name at
/// any depth).
fn exclusion(path: &str) -> String {
    let mut literal = String::with_capacity(path.len() + 8);
    for ch in path.chars() {
        if matches!(ch, '\\' | '*' | '?' | '[' | ']' | '{' | '}' | '!') {
            literal.push('\\');
        }
        literal.push(ch);
    }
    let root = if path.contains('/') { "/" } else { "" };
    format!("--glob=!{root}{literal}")
}

/// Reads stdout until the entry cap cuts the listing or the stream seals.
fn collect_listing(
    services: &dyn Services,
    spec: &SearchSpec,
    limits: &SearchLimits,
    handle: &str,
    deadline: Instant,
) -> Result<CollectOutcome, SearchFailure> {
    let mut collector = Collector::new(spec, limits);
    let mut from = 0_u64;
    let mut seen = 0_u64;
    let mut aligned = true;
    let mut pending = String::new();
    let mut last_text = String::new();
    loop {
        if Instant::now() >= deadline {
            return Err(timeout_failure());
        }
        let slice_ms = wait_slice_ms(deadline);
        let reply = services
            .call(
                subprocess_wire::SERVICE_NAME,
                subprocess_wire::METHOD_WAIT_OUTPUT,
                &json!({
                    "handle": handle,
                    "stream": "stdout",
                    "from": from,
                    "wait_from": seen,
                    "timeout_ms": f64::from(slice_ms),
                    "max_bytes": SEARCH_REPLY_SLICE_BYTES,
                }),
            )
            .map_err(|error| launch_failure(&error))?;
        let read = reply.get("read").cloned().unwrap_or(Value::Null);
        let text = read
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned();
        let next_offset = read
            .get("next_offset")
            .and_then(Value::as_u64)
            .unwrap_or(from);
        let lossy = read.get("lossy").and_then(Value::as_bool).unwrap_or(false);
        let sealed = reply
            .get("sealed")
            .and_then(Value::as_bool)
            .unwrap_or(false);
        if lossy {
            return Err(search_failed(
                "Workspace file search listing exceeded the subprocess retention buffer; narrow the searched directory and retry",
            ));
        }
        seen = seen.max(next_offset);
        let returned = next_offset.saturating_sub(from);
        // A full slice may leave unread bytes behind it even though the
        // collector already sealed (the process exited and its pipe drained).
        let capped_reply = returned >= SEARCH_REPLY_SLICE_BYTES;
        let mut stopped = false;
        // The aligned mode keeps `from` at the byte offset after the last
        // NUL, so a multibyte name split across reads is re-read whole. A
        // trailing partial record may decode to a replacement character
        // (lossy), which changes the decoded length without invalidating the
        // complete prefix before the last NUL; only an untrustworthy prefix
        // (a replacement inside it, or a length past the raw span) falls back
        // to accumulating decoded text from the raw stream offsets.
        if aligned {
            if let Some(last) = text.rfind('\0') {
                let prefix = &text[..=last];
                let suffix = &text[last + 1..];
                let span = next_offset.saturating_sub(from);
                let prefix_len = u64::try_from(prefix.len()).unwrap_or(u64::MAX);
                let suffix_len = u64::try_from(suffix.len()).unwrap_or(u64::MAX);
                let prefix_clean = prefix_len <= span && !prefix.contains('\u{fffd}');
                let suffix_clean = suffix_len <= span && !suffix.contains('\u{fffd}');
                if prefix_clean {
                    stopped = !feed_complete(prefix, &mut collector);
                    from = from.saturating_add(prefix_len);
                } else if suffix_clean {
                    // A valid decoded suffix gives its exact raw length, so
                    // the raw end of the complete prefix is still known even
                    // when an earlier invalid name decoded lossily.
                    stopped = !feed_complete(prefix, &mut collector);
                    from = from.saturating_add(span.saturating_sub(suffix_len));
                } else {
                    aligned = false;
                    from = next_offset;
                    pending.push_str(&text);
                    stopped = !drain_pending(&mut pending, &mut collector);
                }
            } else if returned >= SEARCH_REPLY_SLICE_BYTES {
                // A single record longer than one reply slice: switch to
                // buffered accumulation so `from` keeps advancing.
                aligned = false;
                from = next_offset;
                pending.push_str(&text);
            }
            last_text = text;
        } else {
            from = next_offset;
            pending.push_str(&text);
            stopped = !drain_pending(&mut pending, &mut collector);
        }
        if stopped {
            return Ok(CollectOutcome::Stopped(collector));
        }
        if sealed && !capped_reply {
            let trailing = if aligned {
                last_text.rfind('\0').map_or_else(
                    || last_text.clone(),
                    |index| last_text[index + 1..].to_owned(),
                )
            } else {
                std::mem::take(&mut pending)
            };
            if !trailing.is_empty() && !collector.collect(&trailing) {
                return Ok(CollectOutcome::Stopped(collector));
            }
            return Ok(CollectOutcome::Sealed(collector));
        }
    }
}

/// Feeds the complete NUL-terminated records in `records` to the collector;
/// false once the entry cap rejects a record.
fn feed_complete(records: &str, collector: &mut Collector) -> bool {
    let Some(last) = records.rfind('\0') else {
        return true;
    };
    for record in records[..last].split('\0') {
        if !collector.collect(record) {
            return false;
        }
    }
    true
}

/// Buffers decoded text, feeds its complete records, and keeps the trailing
/// partial record for the next read; false once the entry cap stops the scan.
fn drain_pending(pending: &mut String, collector: &mut Collector) -> bool {
    let Some(last) = pending.rfind('\0') else {
        return true;
    };
    let rest = pending.split_off(last + 1);
    let body_len = pending.len().saturating_sub(1);
    let mut keep_going = true;
    for record in pending[..body_len].split('\0') {
        if !collector.collect(record) {
            keep_going = false;
            break;
        }
    }
    *pending = rest;
    keep_going
}

/// Waits for the process exit facts under the search deadline.
fn await_settled(
    services: &dyn Services,
    handle: &str,
    deadline: Instant,
) -> Result<OutcomeFacts, SearchFailure> {
    loop {
        if Instant::now() >= deadline {
            return Err(timeout_failure());
        }
        let slice_ms = wait_slice_ms(deadline);
        let reply = services
            .call(
                subprocess_wire::SERVICE_NAME,
                subprocess_wire::METHOD_WAIT,
                &json!({ "handle": handle, "timeout_ms": f64::from(slice_ms) }),
            )
            .map_err(|error| launch_failure(&error))?;
        if reply.get("settled").and_then(Value::as_bool) == Some(true) {
            return Ok(OutcomeFacts {
                exit_code: reply.get("exit_code").and_then(Value::as_i64),
                signal: reply
                    .get("signal")
                    .and_then(Value::as_str)
                    .map(str::to_owned),
            });
        }
    }
}

/// Reads the collected stderr tail for exit diagnostics; a read failure is
/// reported on stderr instead of silently erasing the diagnostic.
fn collected_text(services: &dyn Services, handle: &str, stream: &str) -> String {
    match services.call(
        subprocess_wire::SERVICE_NAME,
        subprocess_wire::METHOD_READ,
        &json!({ "handle": handle, "stream": stream, "from": 0 }),
    ) {
        Ok(reply) => reply
            .get("text")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
        Err(error) => {
            eprintln!("fr-web-api: workspace search {stream} read failed for {handle}: {error}");
            String::new()
        }
    }
}

/// Retires one handle row; a transport refusal is reported on stderr so the
/// retained subprocess row is visible to an operator.
fn dispose(services: &dyn Services, handle: &str) {
    if let Err(error) = services.call(
        subprocess_wire::SERVICE_NAME,
        subprocess_wire::METHOD_DISPOSE,
        &json!({ "handle": handle }),
    ) {
        eprintln!("fr-web-api: workspace search dispose failed for {handle}: {error}");
    }
}

/// Terminates one scan process, waits for its managed range to settle within
/// the cleanup budget, and retires the handle row.
fn stop_and_reap(services: &dyn Services, handle: &str) {
    if let Err(error) = services.call(
        subprocess_wire::SERVICE_NAME,
        subprocess_wire::METHOD_TERMINATE,
        &json!({ "handle": handle }),
    ) {
        eprintln!("fr-web-api: workspace search terminate failed for {handle}: {error}");
    }
    let cleanup_deadline = Instant::now() + Duration::from_millis(CLEANUP_BUDGET_MS);
    let mut settled = false;
    loop {
        let remaining = cleanup_deadline.saturating_duration_since(Instant::now());
        if remaining.is_zero() {
            break;
        }
        let slice_ms = u32::try_from(remaining.as_millis().min(u128::from(WAIT_SLICE_MS)))
            .unwrap_or(WAIT_SLICE_MS)
            .max(1);
        let reply = services.call(
            subprocess_wire::SERVICE_NAME,
            subprocess_wire::METHOD_WAIT,
            &json!({ "handle": handle, "timeout_ms": f64::from(slice_ms) }),
        );
        match reply {
            Ok(reply) if reply.get("settled").and_then(Value::as_bool) == Some(true) => {
                settled = true;
                break;
            }
            Ok(_) => {}
            Err(error) => {
                eprintln!(
                    "fr-web-api: workspace search wait failed during cleanup for {handle}: {error}"
                );
                break;
            }
        }
    }
    if !settled {
        // Keep the row so a still-live managed range stays observable and
        // killable; disposing it would orphan the process untracked.
        eprintln!("fr-web-api: workspace search process {handle} did not settle during cleanup");
        return;
    }
    dispose(services, handle);
}

/// The wait duration for one subprocess slice: the remaining deadline capped
/// at the fixed slice length, never zero.
fn wait_slice_ms(deadline: Instant) -> u32 {
    let remaining = deadline.saturating_duration_since(Instant::now());
    let slice = remaining.as_millis().min(u128::from(WAIT_SLICE_MS));
    u32::try_from(slice).unwrap_or(WAIT_SLICE_MS).max(1)
}

/// One listing's match collector (the dsh `createCollector`).
struct Collector {
    needle: String,
    by_path: bool,
    entries: HashMap<String, &'static str>,
    listed: usize,
    max_entries: usize,
    max_results: usize,
}

impl Collector {
    /// Creates one scan's collector from the resolved spec.
    fn new(spec: &SearchSpec, limits: &SearchLimits) -> Self {
        Self {
            needle: spec.query.to_lowercase(),
            by_path: spec.query.contains('/'),
            entries: HashMap::new(),
            listed: 0,
            max_entries: limits.max_entries,
            max_results: limits.max_results,
        }
    }

    /// Admits one listed file and its ancestor directories; false once the
    /// entry cap is reached (the extra file is not admitted).
    fn collect(&mut self, path: &str) -> bool {
        if self.listed == self.max_entries {
            return false;
        }
        self.admit(path, "file");
        let mut end = path.rfind('/');
        while let Some(index) = end {
            if index == 0 {
                break;
            }
            self.admit(&path[..index], "directory");
            end = path[..index].rfind('/');
        }
        self.listed += 1;
        true
    }

    /// Records one entry whose name (or relative path for a `/` query)
    /// contains the needle case-insensitively.
    fn admit(&mut self, path: &str, kind: &'static str) {
        let name = path.rsplit('/').next().unwrap_or(path);
        let haystack = if self.by_path { path } else { name };
        if haystack.to_lowercase().contains(&self.needle) {
            self.entries.insert(path.to_owned(), kind);
        }
    }

    /// Sorts by depth then path (UTF-16 code units, the JS `<` order) and
    /// cuts to the result cap; answers the entries and whether more matched.
    fn finish(self) -> (Vec<SearchMatch>, bool) {
        let mut matches: Vec<SearchMatch> = self
            .entries
            .into_iter()
            .map(|(path, kind)| SearchMatch { path, kind })
            .collect();
        matches.sort_by(|left, right| {
            let depth_left = left.path.matches('/').count();
            let depth_right = right.path.matches('/').count();
            depth_left
                .cmp(&depth_right)
                .then_with(|| cmp_utf16(&left.path, &right.path))
        });
        let truncated = matches.len() > self.max_results;
        matches.truncate(self.max_results);
        (matches, truncated)
    }
}

/// Compares two strings by UTF-16 code units (the JavaScript `<` order).
fn cmp_utf16(left: &str, right: &str) -> std::cmp::Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

/// One `workspace-file/search-failed` failure with a message.
fn search_failed(message: impl Into<String>) -> SearchFailure {
    SearchFailure {
        message: message.into(),
    }
}

/// The search deadline expired (the dsh timeout abort reason).
fn timeout_failure() -> SearchFailure {
    search_failed(
        "Workspace file search timed out; narrow the workspace or increase search.timeoutMs",
    )
}

/// The dsh launch/read failure text with the transport cause.
fn launch_failure(cause: &str) -> SearchFailure {
    search_failed(format!(
        "Could not launch or read workspace file search: {cause}; the subprocess provider must be able to execute the packaged ripgrep binary"
    ))
}

/// The dsh non-zero/non-signal-free exit classification text.
fn exit_failure(exit_code: Option<i64>, signal: Option<&str>, stderr: &str) -> SearchFailure {
    let code = exit_code.map_or_else(|| "null".to_owned(), |code| code.to_string());
    let signal_word = signal.unwrap_or("null");
    let detail = if stderr.is_empty() {
        String::new()
    } else {
        format!(": {stderr}")
    };
    search_failed(format!(
        "Workspace file search exited with code {code} and signal {signal_word}; check the subprocess provider{detail}"
    ))
}
