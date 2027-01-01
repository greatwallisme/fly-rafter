// Rust guideline compliant 2026-12-31
//! `WorkspaceLocation` path validation and resolution (the dsh
//! `workspace-files` path helpers): absolute-path validation, host
//! authorization, and `readBytes` relative-path resolution from an absolute
//! `baseFile`.

use serde_json::{Value, json};

use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

use super::{bad_request, fs_target, transport};

/// Whether a wire path is absolute in POSIX, Windows drive, or UNC
/// syntax (the dsh `assertAbsolutePath`).
fn is_absolute_wire_path(path: &str) -> bool {
    if path.starts_with('/') || path.starts_with("\\\\") {
        return true;
    }
    let bytes = path.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
}

/// Validates one wire path field: absolute and NUL-free, else the dsh
/// `gateway/bad-request` text (`<name> must be an absolute path`).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich"
)]
fn validate_absolute_path(path: &str, name: &str) -> Result<(), RpcResult> {
    if !is_absolute_wire_path(path) || path.contains('\u{0}') {
        return Err(bad_request(format!("{name} must be an absolute path")));
    }
    Ok(())
}

/// Validates one `WorkspaceLocation` object (`{path, hostId?}`) and returns
/// its raw `path` string: a non-object location and a bad `hostId` refuse,
/// and any supplied `hostId` answers not-authorized (fr composes no remote
/// filesystem provider).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich"
)]
fn location_path_field(args: &Value) -> Result<&str, RpcResult> {
    let location = args
        .get("location")
        .and_then(Value::as_object)
        .ok_or_else(|| bad_request("location must be an object with a string path"))?;
    if let Some(host) = location.get("hostId") {
        let host = host
            .as_str()
            .filter(|id| !id.is_empty() && !id.contains('\u{0}'))
            .ok_or_else(|| bad_request("hostId must be a non-empty string when provided"))?;
        return Err(RpcResult::failure(RpcError::new(
            "workspace-file/host-not-authorized",
            format!("Execution host \"{host}\" is not authorized for this Session"),
            json!({ "host": host }),
        )));
    }
    location
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| bad_request("location must carry a string path"))
}

/// Reads and authorizes one `WorkspaceLocation` (`{path, hostId?}`): an
/// optional `hostId` is refused as not authorized, and the returned path is
/// the validated absolute wire path.
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich"
)]
pub(super) fn resolve_location_path(args: &Value) -> Result<String, RpcResult> {
    let raw = location_path_field(args)?;
    validate_absolute_path(raw, "path")?;
    Ok(raw.to_owned())
}

/// Whether a path carries a URL/drive scheme prefix (the dsh relative-path
/// rejection `^[a-z][a-z\d+.-]*:` with the case-insensitive flag).
fn has_scheme_prefix(path: &str) -> bool {
    let mut bytes = path.bytes();
    let Some(first) = bytes.next() else {
        return false;
    };
    if !first.is_ascii_alphabetic() {
        return false;
    }
    for byte in bytes {
        if byte == b':' {
            return true;
        }
        if !(byte.is_ascii_alphanumeric() || matches!(byte, b'+' | b'.' | b'-')) {
            return false;
        }
    }
    false
}

/// The directory part of one absolute path with the last segment dropped
/// (both POSIX and slash-normalized Windows forms).
fn path_dirname(absolute: &str) -> &str {
    match absolute.rfind('/') {
        Some(0) => "/",
        Some(index) => &absolute[..index],
        None => "",
    }
}

/// Lexically resolves `relative` under `base_absolute` in the base path's
/// POSIX syntax (the dsh `posix.resolve(posix.dirname(base), relative)`).
fn resolve_posix_relative(base_absolute: &str, relative: &str) -> String {
    let dir = path_dirname(base_absolute);
    let joined = if dir == "/" {
        format!("/{relative}")
    } else {
        format!("{dir}/{relative}")
    };
    let mut parts: Vec<&str> = Vec::new();
    for part in joined.split('/') {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    if parts.is_empty() {
        "/".to_owned()
    } else {
        format!("/{}", parts.join("/"))
    }
}

/// The root prefix (with its trailing slash) and the index where the
/// below-root segments start for one slash-normalized Windows absolute path.
fn win32_root(base: &str) -> (String, usize) {
    let bytes = base.as_bytes();
    if base.starts_with("//") {
        let mut slashes = base.match_indices('/').skip(2);
        let after_server = slashes.next().map_or(base.len(), |(index, _)| index);
        let after_share = base[after_server + 1..]
            .find('/')
            .map_or(base.len(), |offset| after_server + 1 + offset);
        let prefix = if after_share < base.len() {
            base[..=after_share].to_owned()
        } else {
            format!("{base}/")
        };
        return (prefix.clone(), prefix.len());
    }
    if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
        return (base[..3].to_owned(), 3);
    }
    ("/".to_owned(), 0)
}

/// Lexically resolves `relative` under `base_absolute` in the base path's
/// Windows syntax (the dsh `win32.resolve(win32.dirname(base), relative)`).
fn resolve_win32_relative(base_absolute: &str, relative: &str) -> String {
    let base = base_absolute.replace('\\', "/");
    let (prefix, rest_start) = win32_root(&base);
    let rest = &base[rest_start..];
    let dir_rest = rest.rfind('/').map_or(rest, |index| &rest[..index]);
    let mut parts: Vec<&str> = Vec::new();
    for part in dir_rest.split('/').chain(relative.split('/')) {
        match part {
            "" | "." => {}
            ".." => {
                parts.pop();
            }
            other => parts.push(other),
        }
    }
    format!("{prefix}{}", parts.join("/")).replace('/', "\\")
}

/// Resolves one `readBytes` relative `location.path` against the absolute
/// `baseFile` (the dsh `relativePath`): `baseFile` must be an absolute
/// regular file, `path` must be relative (non-empty, no leading slash, no
/// scheme prefix, no NUL), and the result is lexically resolved from the
/// base file's directory in the base path's syntax. Neither side is
/// confined to the workspace (dsh authorizes the host and absolute path
/// only).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich"
)]
pub(super) fn resolve_related_path(
    services: &dyn Services,
    args: &Value,
    base_file: &str,
) -> Result<String, RpcResult> {
    let relative_raw = location_path_field(args)?;
    validate_absolute_path(base_file, "baseFile")?;
    let relative = relative_raw.replace('\\', "/");
    if relative.is_empty()
        || relative.starts_with('/')
        || has_scheme_prefix(&relative)
        || relative.contains('\u{0}')
    {
        return Err(bad_request(
            "path must be relative when baseFile is provided",
        ));
    }
    let base_target = fs_target(services, base_file)?;
    let base_info = match services.fs_stat(&base_target) {
        Ok(Ok(info)) => info,
        Ok(Err(code)) if code == "FS_NOT_FOUND" => {
            return Err(RpcResult::failure(RpcError::new(
                "workspace-file/not-found",
                format!("no entry at \"{base_file}\""),
                json!({ "path": base_file }),
            )));
        }
        Ok(Err(code)) => {
            return Err(RpcResult::failure(RpcError::new(
                fr_wire::web_rpc::CODE_INTERNAL,
                code,
                json!({ "path": base_file }),
            )));
        }
        Err(error) => return Err(transport(error)),
    };
    if base_info.kind != "file" {
        return Err(RpcResult::failure(RpcError::new(
            "workspace-file/not-regular-file",
            format!("\"{base_file}\" is a {}", base_info.kind),
            json!({ "path": base_file, "kind": base_info.kind }),
        )));
    }
    let absolute = base_target.display_path.as_str();
    Ok(if absolute.starts_with('/') {
        resolve_posix_relative(absolute, &relative)
    } else {
        resolve_win32_relative(absolute, &relative)
    })
}
