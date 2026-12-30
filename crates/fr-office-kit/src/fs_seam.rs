// Rust guideline compliant 2026-12-30
//! The filesystem seam the office kit reads authorized sources through
//! (the dsh `ctx.fs` in-process calls across the plugin boundary).

use fr_host_link::HostLink;
use fr_wire::services::fs;
use serde_json::{Value, json};

/// One resolved filesystem target (the fr fs target wire shape).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsTarget {
    /// Opaque target key.
    pub target_key: String,
    /// Display path.
    pub display_path: String,
}

/// One stat observation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsInfo {
    /// Opaque freshness version.
    pub version: String,
    /// Lowercased kind word (`file`, `directory`, `other`).
    pub kind: String,
    /// Byte size when reported.
    pub size: Option<u64>,
}

/// One filesystem failure (the `FsError` body).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsFailure {
    /// The `FS_*` code.
    pub code: String,
    /// The diagnostic message.
    pub message: String,
}

/// The filesystem operations the kit performs for one source read.
pub trait FsSeam: Send + Sync {
    /// Resolves a path against an optional cwd.
    ///
    /// # Errors
    ///
    /// The filesystem failure.
    fn resolve(&self, path: &str, cwd: Option<&str>) -> Result<FsTarget, FsFailure>;

    /// Stats one target (`None` when missing).
    ///
    /// # Errors
    ///
    /// The filesystem failure.
    fn stat(&self, target: &FsTarget) -> Result<Option<FsInfo>, FsFailure>;

    /// Reads one target's bytes under a cap.
    ///
    /// # Errors
    ///
    /// The filesystem failure (including `FS_TOO_LARGE`).
    fn read_bytes(&self, target: &FsTarget, max_bytes: u64) -> Result<Vec<u8>, FsFailure>;
}

/// The production fs seam over the copied host link.
#[derive(Debug, Clone, Copy)]
pub struct WireFs {
    link: HostLink,
}

impl WireFs {
    /// Builds the seam over one copied vtable.
    #[must_use]
    pub const fn new(link: HostLink) -> Self {
        Self { link }
    }

    fn call(&self, method: u32, payload: &Value) -> Result<Value, FsFailure> {
        let bytes = serde_json::to_vec(payload).map_err(|error| FsFailure {
            code: "FS_IO_ERROR".to_owned(),
            message: format!("fs request encode failed: {error}"),
        })?;
        let reply = self
            .link
            .require(fs::SERVICE_NAME, method, &bytes)
            .map_err(|error| FsFailure {
                code: "FS_IO_ERROR".to_owned(),
                message: error,
            })?;
        let document: Value = serde_json::from_slice(&reply).map_err(|error| FsFailure {
            code: "FS_IO_ERROR".to_owned(),
            message: format!("fs reply decode failed: {error}"),
        })?;
        if let Some(error) = document.get("error") {
            let code = error
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or("FS_IO_ERROR")
                .to_owned();
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .map_or_else(|| error.to_string(), str::to_owned);
            return Err(FsFailure { code, message });
        }
        Ok(document)
    }
}

/// Normalizes the fs kind spelling (`File`/`file`).
fn normalize_kind(value: Option<&Value>) -> String {
    value
        .and_then(Value::as_str)
        .map_or_else(|| "other".to_owned(), str::to_ascii_lowercase)
}

impl FsSeam for WireFs {
    fn resolve(&self, path: &str, cwd: Option<&str>) -> Result<FsTarget, FsFailure> {
        let mut payload = json!({ "path": path });
        if let Some(cwd) = cwd
            && let Some(object) = payload.as_object_mut()
        {
            object.insert("cwd".to_owned(), json!(cwd));
        }
        let document = self.call(fs::METHOD_RESOLVE, &payload)?;
        let target = document.get("target").ok_or_else(|| FsFailure {
            code: "FS_IO_ERROR".to_owned(),
            message: "fs resolve reply lacks target".to_owned(),
        })?;
        Ok(FsTarget {
            target_key: target
                .get("target_key")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            display_path: target
                .get("display_path")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        })
    }

    fn stat(&self, target: &FsTarget) -> Result<Option<FsInfo>, FsFailure> {
        let document = self.call(
            fs::METHOD_STAT,
            &json!({
                "target": {
                    "target_key": target.target_key,
                    "display_path": target.display_path,
                }
            }),
        )?;
        let Some(info) = document.get("info").filter(|value| !value.is_null()) else {
            return Ok(None);
        };
        Ok(Some(FsInfo {
            version: info
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            kind: normalize_kind(info.get("kind")),
            size: info.get("size").and_then(Value::as_u64),
        }))
    }

    fn read_bytes(&self, target: &FsTarget, max_bytes: u64) -> Result<Vec<u8>, FsFailure> {
        let document = self.call(
            fs::METHOD_READ_BYTES,
            &json!({
                "target": {
                    "target_key": target.target_key,
                    "display_path": target.display_path,
                },
                "max_bytes": max_bytes,
            }),
        )?;
        let encoded = document
            .get("bytes")
            .and_then(Value::as_str)
            .ok_or_else(|| FsFailure {
                code: "FS_IO_ERROR".to_owned(),
                message: "fs read reply lacks bytes".to_owned(),
            })?;
        fr_wire::base64::decode_base64(encoded).map_err(|error| FsFailure {
            code: "FS_IO_ERROR".to_owned(),
            message: format!("fs read reply bytes are not base64: {error:?}"),
        })
    }
}
