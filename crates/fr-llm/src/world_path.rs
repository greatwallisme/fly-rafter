//! Execution-world path mapping shared by the meter, provider adapters,
//! and spill seams.
//!
//! The `processPathFromHostPath` rule is pure for the local world and
//! always unavailable for the remote world. Resolving it in-process from
//! the active backend flag keeps path-only readers from requiring
//! `fr-tools-builtin`'s `fs` face while a tool call holds that plugin's
//! instance lock across an approval wait.

use serde_json::Value;

/// Parses the `fs-backend` selector value into its remote-world bit.
#[must_use]
pub fn backend_from_word(word: &str) -> Option<bool> {
    match word {
        "local" => Some(false),
        "ssh" => Some(true),
        _ => None,
    }
}

/// The `fs-backend` word for a resolved remote-world bit.
#[must_use]
pub const fn backend_word(remote: bool) -> &'static str {
    if remote { "ssh" } else { "local" }
}

/// Maps one absolute harness-host path into the execution world.
///
/// The local backend resolves absolute spellings lexically, while the
/// remote world stays unavailable (the dsh fs-ssh `processPathFromHostPath`
/// no-path arm).
#[must_use]
pub fn process_path_from_host_path(remote: bool, host_path: &str) -> Option<String> {
    if remote {
        None
    } else {
        fr_fs_domain::fs_domain::FsDomain::process_path_from_host_path(host_path)
    }
}

/// Reads the active filesystem backend from the `llm` service
/// (`METHOD_FS_BACKEND`), returning the remote-world bit.
///
/// # Errors
///
/// The require refusal, malformed reply, or unknown backend word.
pub fn fetch_remote_world<F>(require: F) -> Result<bool, String>
where
    F: FnOnce(&str, u32, &[u8]) -> Result<Vec<u8>, String>,
{
    let reply = require(
        fr_wire::services::llm::SERVICE_NAME,
        fr_wire::services::llm::METHOD_FS_BACKEND,
        b"{}",
    )?;
    let document: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("llm fs-backend reply decode failed: {error}"))?;
    let backend = document
        .get("backend")
        .and_then(Value::as_str)
        .ok_or_else(|| "llm fs-backend reply requires a backend word".to_owned())?;
    backend_from_word(backend)
        .ok_or_else(|| format!("llm fs-backend reply carried unknown backend {backend:?}"))
}

/// Reads the active filesystem backend with fail-closed semantics.
///
/// Any refusal, malformed reply, or unknown backend word is treated as
/// the remote no-path world so an unknown execution world never maps host
/// paths locally. The diagnostic is returned for the caller's log sink.
#[must_use]
pub fn fetch_remote_world_fail_closed<F>(require: F) -> (bool, Option<String>)
where
    F: FnOnce(&str, u32, &[u8]) -> Result<Vec<u8>, String>,
{
    match fetch_remote_world(require) {
        Ok(remote) => (remote, None),
        Err(error) => (true, Some(error)),
    }
}
