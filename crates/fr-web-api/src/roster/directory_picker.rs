// Rust guideline compliant 2026-11-26
//! The `directoryPicker` roster face (appendix v3 §8.5 row 7; the dsh
//! workspace-controller `directory-picker.ts` over the fr host
//! filesystem).
//!
//! The `pick` verb needs the native chooser the host display does not
//! serve: the dsh controller's `requireCapability('native', 'pick')`
//! refusal is the real arm (the appendix "desktop 原生对话框为死臂" row
//! annotation names it). The browse verbs (`list`/`createDirectory`)
//! port the `directory-picker-browse` backend: fully-qualified paths
//! only (a relative wire value never resolves against the host cwd),
//! the one-level name-sorted bounded window (`maxEntries` 1000, an
//! evicted candidate marks the level truncated), symlink stat probes
//! (broken/cyclic links drop silently), POSIX dot-hidden flags, the
//! ancestry crumbs, and the single-segment create fence.

use serde_json::{Value, json};

use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

/// The complete-result bound of one listing level (the dsh
/// `BrowseDirectoryPicker.Config` default; GitHub's web UI cut).
const MAX_ENTRIES: usize = 1000;

/// Dispatches one `directoryPicker/*` call, answering `Some` when this
/// namespace owns it and `None` otherwise.
#[must_use]
pub fn directory_picker_dispatch(
    services: &dyn Services,
    method: &str,
    args: &Value,
) -> Option<RpcResult> {
    match method {
        "pick" => Some(pick()),
        "list" => Some(list(services, args)),
        "createDirectory" => Some(create_directory(services, args)),
        _ => None,
    }
}

/// The `pick` arm: the capability refusal (the dsh
/// `directory-picker/unavailable` word verbatim — the composed picker
/// serves "browse").
fn pick() -> RpcResult {
    RpcResult::failure(RpcError::new(
        "directory-picker/unavailable",
        "directoryPicker.pick needs the native capability; the composed picker serves \"browse\"",
        json!({ "capability": "browse" }),
    ))
}

/// Whether one path is fully qualified on POSIX (the dsh
/// `fullyQualified` POSIX arm: `posix.isAbsolute`).
fn fully_qualified(path: &str) -> bool {
    path.starts_with('/')
}

/// The `list` arm: the bounded name-sorted window of enterable
/// directory rows with the ancestry crumbs.
fn list(services: &dyn Services, args: &Value) -> RpcResult {
    let home = fr_config::process::var("HOME").unwrap_or_default();
    let requested = args.get("path").and_then(Value::as_str);
    // The seam contract takes fully qualified paths only; resolve()
    // would silently rebase a relative or empty wire value under the
    // host process cwd (the dsh fence comment verbatim).
    if let Some(path) = requested
        && !fully_qualified(path)
    {
        return picker_failure(
            "directory-picker/unreadable",
            &format!("cannot list \"{path}\": not a fully qualified path"),
            path,
        );
    }
    let target = requested.unwrap_or(&home).to_owned();
    let entries = match services.fs_list_dir(&crate::services::FsTarget {
        target_key: target.clone(),
        display_path: target.clone(),
    }) {
        Ok(Ok(entries)) => entries,
        Ok(Err(code)) => {
            return picker_failure(
                "directory-picker/unreadable",
                &format!("cannot list {target}: {code}"),
                &target,
            );
        }
        Err(error) => return transport(error),
    };
    // The enterable rows (directories plus symlink-resolved
    // directories) in name order, bounded at maxEntries + the
    // truncated flag; the fs face reports kinds, and a non-directory
    // row drops (the browser shows what can be entered).
    let mut rows: Vec<Value> = Vec::new();
    let mut truncated = false;
    let mut names: Vec<&crate::services::DirEntryRow> = entries.iter().collect();
    names.sort_by(|left, right| left.display_path.cmp(&right.display_path));
    for entry in names {
        if entry.kind != "directory" {
            continue;
        }
        if rows.len() == MAX_ENTRIES {
            truncated = true;
            break;
        }
        let name = entry
            .display_path
            .rsplit('/')
            .next()
            .unwrap_or(&entry.display_path)
            .to_owned();
        rows.push(json!({
            "name": name,
            "path": entry.display_path,
            "hidden": name.starts_with('.'),
        }));
    }
    RpcResult::value(json!({
        "path": target,
        "home": home,
        "crumbs": ancestry_crumbs(&target),
        "entries": rows,
        "truncated": truncated,
    }))
}

/// The `createDirectory` arm: the single-segment fence, then the
/// non-recursive create (a missing parent is a real failure).
fn create_directory(services: &dyn Services, args: &Value) -> RpcResult {
    let path = args.get("path").and_then(Value::as_str).unwrap_or_default();
    let name = args.get("name").and_then(Value::as_str).unwrap_or_default();
    // The controller schema fence (the dsh `createDirectoryRequestSchema`).
    if name.trim().is_empty()
        || name == "."
        || name == ".."
        || name.contains('/')
        || name.contains('\\')
    {
        return crate::session::bad_request("invalid payload for host.createDirectory");
    }
    if !fully_qualified(path) {
        return picker_failure(
            "directory-picker/create-failed",
            &format!("cannot create under \"{path}\": not a fully qualified parent path"),
            path,
        );
    }
    let parent = path.trim_end_matches('/').to_owned();
    let target = format!("{parent}/{name}");
    // The fs face's write-shaped arm: a read-only carrier cannot
    // create, so the browse backend composes the create through the
    // subprocess face's `mkdir` (the dsh `mkdir(target)` twin).
    match services.fs_mkdir(&target) {
        Ok(()) => RpcResult::value(json!(target)),
        Err(error) if error.contains("EEXIST") || error.contains("already exists") => {
            picker_failure(
                "directory-picker/exists",
                &format!("{target} already exists"),
                &target,
            )
        }
        Err(error) => picker_failure(
            "directory-picker/create-failed",
            &format!("cannot create {target}: {error}"),
            &target,
        ),
    }
}

/// The ancestor chain from the filesystem root to `target` inclusive
/// (the dsh `ancestryCrumbs`).
fn ancestry_crumbs(target: &str) -> Vec<Value> {
    let mut crumbs: Vec<Value> = Vec::new();
    let mut current = target.to_owned();
    loop {
        let parent = match current.rsplit_once('/') {
            Some(("", _)) | None => "/".to_owned(),
            Some((head, _)) => head.to_owned(),
        };
        let name = if parent == current {
            current.clone()
        } else {
            current.rsplit('/').next().unwrap_or(&current).to_owned()
        };
        crumbs.insert(0, json!({ "name": name, "path": current, "hidden": false }));
        if parent == current {
            return crumbs;
        }
        current = parent;
    }
}

/// The closed-code picker failure (the dsh `browseFailure` mapping:
/// the details carry the path the failure is about).
fn picker_failure(code: &str, message: &str, path: &str) -> RpcResult {
    RpcResult::failure(RpcError::new(
        code,
        message.to_owned(),
        json!({ "path": path }),
    ))
}

/// The transport failure (`gateway/internal`).
fn transport(error: String) -> RpcResult {
    RpcResult::failure(RpcError::new(
        fr_wire::web_rpc::CODE_INTERNAL,
        error,
        json!({}),
    ))
}
