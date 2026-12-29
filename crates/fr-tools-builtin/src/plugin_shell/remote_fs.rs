use super::HostLink;
use serde_json::Value;
use serde_json::json;

/// The remote filesystem backend over the granted `'fs-ssh'` provider face
/// (PRD 19.2 entry 141 structural carrier).
pub(super) struct WireRemoteFs {
    pub(super) link: HostLink,
}

impl WireRemoteFs {
    pub(super) fn call(
        &self,
        method: u32,
        payload: &Value,
    ) -> Result<Value, crate::fs_types::FsError> {
        let bytes = serde_json::to_vec(payload).map_err(|error| {
            crate::fs_types::FsError::new(
                crate::fs_types::FsErrorCode::IoError,
                format!("fs-ssh payload encode failed: {error}"),
            )
        })?;
        let reply = self
            .link
            .require_status(fr_wire::services::fs_ssh::SERVICE_NAME, method, &bytes)
            .map_err(|(status, body)| remote_fs_error(&body, status))?;
        serde_json::from_slice(&reply).map_err(|error| {
            crate::fs_types::FsError::new(
                crate::fs_types::FsErrorCode::IoError,
                format!("fs-ssh reply decode failed: {error}"),
            )
        })
    }
}

pub(super) fn fs_code_from_word(word: &str) -> Option<crate::fs_types::FsErrorCode> {
    use crate::fs_types::FsErrorCode;
    Some(match word {
        "FS_NOT_FOUND" => FsErrorCode::NotFound,
        "FS_NOT_DIRECTORY" => FsErrorCode::NotDirectory,
        "FS_NOT_TEXT" => FsErrorCode::NotText,
        "FS_NOT_REGULAR_FILE" => FsErrorCode::NotRegularFile,
        "FS_TOO_LARGE" => FsErrorCode::TooLarge,
        "FS_PERMISSION_DENIED" => FsErrorCode::PermissionDenied,
        "FS_SANDBOX_DENIED" => FsErrorCode::SandboxDenied,
        "FS_IO_ERROR" => FsErrorCode::IoError,
        "FS_STALE_VERSION" => FsErrorCode::StaleVersion,
        "FS_NOT_OBSERVED" => FsErrorCode::NotObserved,
        "FS_EDIT_NOT_FOUND" => FsErrorCode::EditNotFound,
        "FS_AMBIGUOUS_EDIT" => FsErrorCode::AmbiguousEdit,
        "FS_ABORTED" => FsErrorCode::Aborted,
        "FS_PATCH_MISMATCH" => FsErrorCode::PatchMismatch,
        "FS_SAME_TARGET" => FsErrorCode::SameTarget,
        "FS_ALREADY_EXISTS" => FsErrorCode::AlreadyExists,
        _ => return None,
    })
}

pub(super) fn remote_fs_error(body: &[u8], status: i32) -> crate::fs_types::FsError {
    use crate::fs_types::FsError;
    use crate::fs_types::FsErrorCode;
    if let Ok(value) = serde_json::from_slice::<Value>(body)
        && let Some(error) = value.get("error")
    {
        let (message, code) = error.as_object().map_or_else(
            || {
                (
                    error
                        .as_str()
                        .unwrap_or("remote filesystem operation failed")
                        .to_owned(),
                    None,
                )
            },
            |object| {
                (
                    object
                        .get("message")
                        .and_then(Value::as_str)
                        .unwrap_or("remote filesystem operation failed")
                        .to_owned(),
                    object.get("code").and_then(Value::as_str),
                )
            },
        );
        return FsError::new(
            code.and_then(fs_code_from_word)
                .unwrap_or(FsErrorCode::IoError),
            message,
        );
    }
    FsError::new(
        FsErrorCode::IoError,
        format!(
            "remote filesystem call failed with host status {status}: {}",
            String::from_utf8_lossy(body)
        ),
    )
}

pub(super) fn decode_target_value(
    value: &Value,
) -> Result<crate::fs_types::FsTarget, crate::fs_types::FsError> {
    serde_json::from_value(value.clone()).map_err(|error| {
        crate::fs_types::FsError::new(
            crate::fs_types::FsErrorCode::IoError,
            format!("remote target decode failed: {error}"),
        )
    })
}

pub(super) fn decode_reply_field<T: serde::de::DeserializeOwned>(
    reply: &Value,
    field: &str,
) -> Result<T, crate::fs_types::FsError> {
    let value = reply.get(field).cloned().ok_or_else(|| {
        crate::fs_types::FsError::new(
            crate::fs_types::FsErrorCode::IoError,
            format!("remote reply is missing `{field}`"),
        )
    })?;
    serde_json::from_value(value).map_err(|error| {
        crate::fs_types::FsError::new(
            crate::fs_types::FsErrorCode::IoError,
            format!("remote reply `{field}` decode failed: {error}"),
        )
    })
}

impl crate::fs_domain::RemoteFs for WireRemoteFs {
    fn resolve(
        &self,
        path: &str,
        cwd: Option<&str>,
    ) -> Result<crate::fs_types::FsTarget, crate::fs_types::FsError> {
        let mut payload = json!({ "path": path });
        if let Some(cwd) = cwd {
            payload["cwd"] = json!(cwd);
        }
        let reply = self.call(fr_wire::services::fs_ssh::METHOD_RESOLVE, &payload)?;
        let target = reply.get("target").ok_or_else(|| {
            crate::fs_types::FsError::new(
                crate::fs_types::FsErrorCode::IoError,
                "fs-ssh resolve reply requires target",
            )
        })?;
        decode_target_value(target)
    }

    fn stat(
        &self,
        target: &crate::fs_types::FsTarget,
    ) -> Result<Option<crate::fs_types::FsInfo>, crate::fs_types::FsError> {
        let reply = self.call(
            fr_wire::services::fs_ssh::METHOD_STAT,
            &json!({ "target": target }),
        )?;
        let info = reply.get("info").cloned().unwrap_or(Value::Null);
        if info.is_null() {
            return Ok(None);
        }
        serde_json::from_value(info).map(Some).map_err(|error| {
            crate::fs_types::FsError::new(
                crate::fs_types::FsErrorCode::IoError,
                format!("remote info decode failed: {error}"),
            )
        })
    }

    fn lstat(
        &self,
        path: &str,
        cwd: Option<&str>,
    ) -> Result<Option<crate::fs_types::FsPathInfo>, crate::fs_types::FsError> {
        let mut payload = json!({ "path": path });
        if let Some(cwd) = cwd {
            payload["cwd"] = json!(cwd);
        }
        let reply = self.call(fr_wire::services::fs_ssh::METHOD_LSTAT, &payload)?;
        let info = reply.get("info").cloned().unwrap_or(Value::Null);
        if info.is_null() {
            return Ok(None);
        }
        serde_json::from_value(info).map(Some).map_err(|error| {
            crate::fs_types::FsError::new(
                crate::fs_types::FsErrorCode::IoError,
                format!("remote path info decode failed: {error}"),
            )
        })
    }

    fn read_text(
        &self,
        target: &crate::fs_types::FsTarget,
    ) -> Result<String, crate::fs_types::FsError> {
        let reply = self.call(
            fr_wire::services::fs_ssh::METHOD_READ_TEXT,
            &json!({ "target": target }),
        )?;
        decode_reply_field(&reply, "text")
    }

    fn stream_open(
        &self,
        target: &crate::fs_types::FsTarget,
    ) -> Result<String, crate::fs_types::FsError> {
        let reply = self.call(
            fr_wire::services::fs_ssh::METHOD_STREAM_OPEN,
            &json!({ "target": target }),
        )?;
        decode_reply_field(&reply, "id")
    }

    fn stream_next(&self, id: &str) -> Result<(bool, String), crate::fs_types::FsError> {
        let reply = self.call(
            fr_wire::services::fs_ssh::METHOD_STREAM_NEXT,
            &json!({ "id": id }),
        )?;
        Ok((
            reply.get("done").and_then(Value::as_bool).unwrap_or(true),
            reply
                .get("value")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
        ))
    }

    fn stream_close(&self, id: &str) {
        let _ignored = self.call(
            fr_wire::services::fs_ssh::METHOD_STREAM_CLOSE,
            &json!({ "id": id }),
        );
    }

    fn read_bytes(
        &self,
        target: &crate::fs_types::FsTarget,
        max_bytes: u64,
    ) -> Result<Vec<u8>, crate::fs_types::FsError> {
        let reply = self.call(
            fr_wire::services::fs_ssh::METHOD_READ_BYTES,
            &json!({ "target": target, "max_bytes": max_bytes }),
        )?;
        let encoded: String = decode_reply_field(&reply, "bytes")?;
        fr_wire::base64::decode_base64(&encoded).map_err(|_error| {
            crate::fs_types::FsError::new(
                crate::fs_types::FsErrorCode::IoError,
                "remote bytes reply is not valid base64",
            )
        })
    }

    fn read_byte_range(
        &self,
        target: &crate::fs_types::FsTarget,
        offset: u64,
        length: u64,
    ) -> Result<Vec<u8>, crate::fs_types::FsError> {
        let reply = self.call(
            fr_wire::services::fs_ssh::METHOD_READ_BYTE_RANGE,
            &json!({ "target": target, "offset": offset, "length": length }),
        )?;
        let encoded: String = decode_reply_field(&reply, "bytes")?;
        fr_wire::base64::decode_base64(&encoded).map_err(|_error| {
            crate::fs_types::FsError::new(
                crate::fs_types::FsErrorCode::IoError,
                "remote bytes reply is not valid base64",
            )
        })
    }

    fn list_dir(
        &self,
        target: &crate::fs_types::FsTarget,
    ) -> Result<Vec<crate::fs_types::FsDirEntry>, crate::fs_types::FsError> {
        let reply = self.call(
            fr_wire::services::fs_ssh::METHOD_LIST_DIR,
            &json!({ "target": target }),
        )?;
        decode_reply_field(&reply, "entries")
    }

    fn mkdir(
        &self,
        path: &str,
        cwd: Option<&str>,
        policy: Option<&Value>,
    ) -> Result<String, crate::fs_types::FsError> {
        let mut payload = json!({ "path": path });
        if let Some(cwd) = cwd {
            payload["cwd"] = json!(cwd);
        }
        if let Some(policy) = policy {
            payload["policy"] = policy.clone();
        }
        let reply = self.call(fr_wire::services::fs_ssh::METHOD_MKDIR, &payload)?;
        decode_reply_field(&reply, "target")
    }

    fn write_text(
        &self,
        target: &crate::fs_types::FsTarget,
        content: &str,
        expected: Option<&crate::fs_types::FsWriteIntent>,
        policy: Option<&Value>,
    ) -> Result<crate::fs_types::FsWriteOutcome, crate::fs_types::FsError> {
        let mut payload = json!({
            "target": target,
            "content": content,
        });
        if let Some(expected) = expected {
            payload["expected"] = serde_json::to_value(expected).map_err(|error| {
                crate::fs_types::FsError::new(
                    crate::fs_types::FsErrorCode::IoError,
                    format!("write intent encode failed: {error}"),
                )
            })?;
        }
        if let Some(policy) = policy {
            payload["policy"] = policy.clone();
        }
        let reply = self.call(fr_wire::services::fs_ssh::METHOD_WRITE_TEXT, &payload)?;
        decode_reply_field(&reply, "outcome")
    }

    fn edit_text(
        &self,
        target: &crate::fs_types::FsTarget,
        edit: &crate::fs_types::FsEditRequest,
        expected: Option<&str>,
        policy: Option<&Value>,
    ) -> Result<crate::fs_types::FsEditOutcome, crate::fs_types::FsError> {
        let mut payload = json!({
            "target": target,
            "edit": serde_json::to_value(edit).map_err(|error| {
                crate::fs_types::FsError::new(
                    crate::fs_types::FsErrorCode::IoError,
                    format!("edit encode failed: {error}"),
                )
            })?,
        });
        if let Some(version) = expected {
            payload["expected"] = json!({ "version": version });
        }
        if let Some(policy) = policy {
            payload["policy"] = policy.clone();
        }
        let reply = self.call(fr_wire::services::fs_ssh::METHOD_EDIT_TEXT, &payload)?;
        decode_reply_field(&reply, "outcome")
    }

    fn patch_text(
        &self,
        target: &crate::fs_types::FsTarget,
        hunks: &[crate::fs_patch::PatchHunk],
        expected: Option<&str>,
        policy: Option<&Value>,
    ) -> Result<crate::fs_types::FsEditOutcome, crate::fs_types::FsError> {
        let mut payload = json!({
            "target": target,
            "hunks": serde_json::to_value(hunks).map_err(|error| {
                crate::fs_types::FsError::new(
                    crate::fs_types::FsErrorCode::IoError,
                    format!("hunks encode failed: {error}"),
                )
            })?,
        });
        if let Some(version) = expected {
            payload["expected"] = json!({ "version": version });
        }
        if let Some(policy) = policy {
            payload["policy"] = policy.clone();
        }
        let reply = self.call(fr_wire::services::fs_ssh::METHOD_PATCH_TEXT, &payload)?;
        decode_reply_field(&reply, "outcome")
    }

    fn delete_file(
        &self,
        target: &crate::fs_types::FsTarget,
        expected: Option<&str>,
        policy: Option<&Value>,
    ) -> Result<crate::fs_types::FsDeleteOutcome, crate::fs_types::FsError> {
        let mut payload = json!({ "target": target });
        if let Some(version) = expected {
            payload["expected"] = json!({ "version": version });
        }
        if let Some(policy) = policy {
            payload["policy"] = policy.clone();
        }
        let reply = self.call(fr_wire::services::fs_ssh::METHOD_DELETE_FILE, &payload)?;
        decode_reply_field(&reply, "outcome")
    }

    fn move_file(
        &self,
        source: &crate::fs_types::FsTarget,
        destination: &crate::fs_types::FsTarget,
        options: &crate::fs_types::FsMoveOptions,
        policy: Option<&Value>,
    ) -> Result<crate::fs_types::FsMoveOutcome, crate::fs_types::FsError> {
        let mut payload = json!({
            "source": source,
            "destination": destination,
            "options": serde_json::to_value(options).map_err(|error| {
                crate::fs_types::FsError::new(
                    crate::fs_types::FsErrorCode::IoError,
                    format!("move options encode failed: {error}"),
                )
            })?,
        });
        if let Some(policy) = policy {
            payload["policy"] = policy.clone();
        }
        let reply = self.call(fr_wire::services::fs_ssh::METHOD_MOVE_FILE, &payload)?;
        decode_reply_field(&reply, "outcome")
    }
}

/// The standing sandbox-policy resolution over the wire (the dsh
/// `ctx.sandboxPolicy.resolve()` consumption).
pub(super) struct WireStandingPolicy {
    pub(super) link: HostLink,
}

impl crate::fs_domain::StandingPolicy for WireStandingPolicy {
    fn resolve(&self, session: Option<&str>) -> Result<Value, String> {
        let payload = session.map_or_else(|| json!({}), |session| json!({ "session": session }));
        let bytes = serde_json::to_vec(&payload)
            .map_err(|error| format!("policy encode failed: {error}"))?;
        let reply = self.link.require(
            fr_wire::services::sandbox_policy::SERVICE_NAME,
            fr_wire::services::sandbox_policy::METHOD_RESOLVE,
            &bytes,
        )?;
        serde_json::from_slice(&reply).map_err(|error| format!("policy decode failed: {error}"))
    }
}
