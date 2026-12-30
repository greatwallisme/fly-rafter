// Rust guideline compliant 2026-12-30
//! The cross-plugin seams the Office tools consume: filesystem,
//! working-directory, attachments, LLM model info, subagents, the Office
//! provider, the agent tool set, and the session request header.

use fr_host_link::HostLink;
use fr_wire::services::{
    agent, attachments, fs, llm, office_kit, session_persistence, subagents, tools,
    working_directory,
};
use serde_json::{Value, json};

/// One resolved fs target.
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
    /// Freshness version.
    pub version: String,
    /// Lowercased kind word.
    pub kind: String,
    /// Byte size when reported.
    pub size: Option<u64>,
}

/// One filesystem failure body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FsFailure {
    /// The `FS_*` code.
    pub code: String,
    /// Diagnostic message.
    pub message: String,
}

/// One Office provider failure body.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficeFailure {
    /// Error class name.
    pub name: String,
    /// Stable code.
    pub code: String,
    /// Diagnostic message.
    pub message: String,
}

/// The attachment admission limits.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentLimits {
    /// Per-image byte limit.
    pub image_bytes: u64,
    /// Image count limit per message.
    pub images_per_message: u64,
    /// Aggregate image bytes per message.
    pub message_image_bytes: u64,
    /// Per-image pixel limit.
    pub image_pixels: u64,
    /// Per-image dimension limit.
    pub image_dimension: u64,
}

/// One image to persist.
#[derive(Debug, Clone)]
pub struct SaveImage {
    /// Raw PNG bytes.
    pub data: Vec<u8>,
    /// Media type word.
    pub media_type: String,
    /// Display name.
    pub name: String,
}

/// One persisted image reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImageRef {
    /// Durable attachment id.
    pub attachment_id: String,
    /// Stored media type.
    pub media_type: String,
    /// Stored byte count.
    pub bytes: u64,
    /// Stored width.
    pub width: u32,
    /// Stored height.
    pub height: u32,
    /// Original dimensions when normalization scaled the image.
    pub original_dimensions: Option<(u32, u32)>,
}

/// One attachment failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttachmentFailure {
    /// Attachment code.
    pub code: String,
    /// Diagnostic message.
    pub message: String,
}

/// One subagent failure.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SubagentFailure {
    /// Subagent code.
    pub code: String,
    /// Diagnostic message.
    pub message: String,
}

/// The model route the calling step executes under.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    /// Provider key.
    pub provider: String,
    /// Model id.
    pub model: String,
}

/// The complete seam set the Office tool bodies call.
pub trait Backend: Send + Sync {
    /// Ensures the calling session's working directory.
    ///
    /// # Errors
    ///
    /// The working-directory failure text.
    fn working_directory_ensure(&self, agent: &str) -> Result<String, String>;

    /// Resolves a path against a cwd.
    ///
    /// # Errors
    ///
    /// The filesystem failure.
    fn fs_resolve(&self, path: &str, cwd: &str) -> Result<FsTarget, FsFailure>;

    /// Stats one target.
    ///
    /// # Errors
    ///
    /// The filesystem failure.
    fn fs_stat(&self, target: &FsTarget) -> Result<Option<FsInfo>, FsFailure>;

    /// Reads one byte window.
    ///
    /// # Errors
    ///
    /// The filesystem failure.
    fn fs_read_byte_range(
        &self,
        target: &FsTarget,
        offset: u64,
        length: u64,
    ) -> Result<Vec<u8>, FsFailure>;

    /// Maps an absolute Host path into the execution world.
    fn fs_process_path_from_host_path(&self, path: &str) -> Option<String>;

    /// Calls one Office provider method; classified failures ride `Err`.
    ///
    /// # Errors
    ///
    /// The provider failure body.
    fn office_call(&self, method: u32, payload: &Value) -> Result<Value, OfficeFailure>;

    /// Reads the attachment admission limits.
    ///
    /// # Errors
    ///
    /// The transport refusal.
    fn attachment_limits(&self) -> Result<AttachmentLimits, String>;

    /// Persists one image batch.
    ///
    /// # Errors
    ///
    /// The attachment failure body.
    fn save_images(&self, images: &[SaveImage]) -> Result<Vec<ImageRef>, AttachmentFailure>;

    /// Resolves one route's input modalities.
    ///
    /// # Errors
    ///
    /// The LLM refusal text.
    fn llm_input_modalities(&self, provider: &str, model: &str) -> Result<Vec<String>, String>;

    /// Resolves the live subagent tree root of one caller.
    ///
    /// # Errors
    ///
    /// The subagent failure body.
    fn subagents_root_of(&self, agent: &str) -> Result<String, SubagentFailure>;

    /// Replaces one source's Agent tool set.
    ///
    /// # Errors
    ///
    /// The tools refusal text.
    fn set_agent_tools(&self, agent: &str, source: &str, names: &[String]) -> Result<(), String>;

    /// Reads a session's latest request-header tool names.
    ///
    /// # Errors
    ///
    /// The persistence refusal text.
    fn request_header_tools(&self, session: &str) -> Result<Vec<String>, String>;

    /// Reads a session's latest request-header route config.
    ///
    /// # Errors
    ///
    /// The persistence refusal text.
    fn request_header_route(&self, session: &str) -> Result<Option<Route>, String>;

    /// Lists the live Agent session ids.
    ///
    /// # Errors
    ///
    /// The agent refusal text.
    fn live_agents(&self) -> Result<Vec<String>, String>;
}

/// Extracts the JSON body from a host failure text (the wrapper is
/// `require <service>.<method> failed with host status N: <body>`).
fn host_error_body(text: &str) -> Option<Value> {
    let start = text.find('{')?;
    serde_json::from_str(&text[start..]).ok()
}

fn parse_fs_failure(document: &Value) -> Option<FsFailure> {
    let error = document.get("error")?;
    Some(FsFailure {
        code: error
            .get("code")
            .and_then(Value::as_str)
            .unwrap_or("FS_IO_ERROR")
            .to_owned(),
        message: error
            .get("message")
            .and_then(Value::as_str)
            .map_or_else(|| error.to_string(), str::to_owned),
    })
}

/// The production backend over the copied host link.
pub struct WireBackend {
    link: HostLink,
}

impl std::fmt::Debug for WireBackend {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireBackend").finish_non_exhaustive()
    }
}

impl WireBackend {
    /// Builds the backend over one copied vtable.
    #[must_use]
    pub const fn new(link: HostLink) -> Self {
        Self { link }
    }

    fn require_json(&self, service: &str, method: u32, payload: &Value) -> Result<Value, String> {
        let bytes = serde_json::to_vec(payload)
            .map_err(|error| format!("{service} request encode failed: {error}"))?;
        let reply = self.link.require(service, method, &bytes)?;
        serde_json::from_slice(&reply)
            .map_err(|error| format!("{service} reply decode failed: {error}"))
    }

    fn fs_call(&self, method: u32, payload: &Value) -> Result<Value, FsFailure> {
        let document = self
            .require_json(fs::SERVICE_NAME, method, payload)
            .map_err(|message| FsFailure {
                code: "FS_IO_ERROR".to_owned(),
                message,
            })?;
        if let Some(failure) = parse_fs_failure(&document) {
            return Err(failure);
        }
        Ok(document)
    }
}

fn target_doc(target: &FsTarget) -> Value {
    json!({
        "target_key": target.target_key,
        "display_path": target.display_path,
    })
}

impl Backend for WireBackend {
    fn working_directory_ensure(&self, agent: &str) -> Result<String, String> {
        let reply = self
            .require_json(
                working_directory::SERVICE_NAME,
                working_directory::METHOD_ENSURE,
                &json!({ "agent": agent }),
            )
            .map_err(|detail| fr_wire::outbound::error_message(&detail))?;
        reply
            .get("cwd")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| "working-directory ensure answered no cwd".to_owned())
    }

    fn fs_resolve(&self, path: &str, cwd: &str) -> Result<FsTarget, FsFailure> {
        let document = self.fs_call(fs::METHOD_RESOLVE, &json!({ "path": path, "cwd": cwd }))?;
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

    fn fs_stat(&self, target: &FsTarget) -> Result<Option<FsInfo>, FsFailure> {
        let document = self.fs_call(fs::METHOD_STAT, &json!({ "target": target_doc(target) }))?;
        let Some(info) = document.get("info").filter(|value| !value.is_null()) else {
            return Ok(None);
        };
        Ok(Some(FsInfo {
            version: info
                .get("version")
                .and_then(Value::as_str)
                .unwrap_or_default()
                .to_owned(),
            kind: info
                .get("kind")
                .and_then(Value::as_str)
                .map_or_else(|| "other".to_owned(), str::to_ascii_lowercase),
            size: info.get("size").and_then(Value::as_u64),
        }))
    }

    fn fs_read_byte_range(
        &self,
        target: &FsTarget,
        offset: u64,
        length: u64,
    ) -> Result<Vec<u8>, FsFailure> {
        let document = self.fs_call(
            fs::METHOD_READ_BYTE_RANGE,
            &json!({
                "target": target_doc(target),
                "offset": offset,
                "length": length,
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

    fn fs_process_path_from_host_path(&self, path: &str) -> Option<String> {
        let reply = self
            .require_json(
                fs::SERVICE_NAME,
                fs::METHOD_PROCESS_PATH_FROM_HOST_PATH,
                &json!({ "hostPath": path }),
            )
            .ok()?;
        reply.get("path").and_then(Value::as_str).map(str::to_owned)
    }

    fn office_call(&self, method: u32, payload: &Value) -> Result<Value, OfficeFailure> {
        let document = match self.require_json(office_kit::SERVICE_NAME, method, payload) {
            Ok(document) => document,
            Err(message) => {
                if let Some(body) = host_error_body(&message)
                    && let Some(error) = body.get("error")
                {
                    return Err(OfficeFailure {
                        name: error
                            .get("name")
                            .and_then(Value::as_str)
                            .unwrap_or("OfficeKitError")
                            .to_owned(),
                        code: error
                            .get("code")
                            .and_then(Value::as_str)
                            .unwrap_or("failed")
                            .to_owned(),
                        message: error
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or(&message)
                            .to_owned(),
                    });
                }
                return Err(OfficeFailure {
                    name: "Error".to_owned(),
                    code: "failed".to_owned(),
                    message,
                });
            }
        };
        if let Some(error) = document.get("error") {
            return Err(OfficeFailure {
                name: error
                    .get("name")
                    .and_then(Value::as_str)
                    .unwrap_or("OfficeKitError")
                    .to_owned(),
                code: error
                    .get("code")
                    .and_then(Value::as_str)
                    .unwrap_or("failed")
                    .to_owned(),
                message: error
                    .get("message")
                    .and_then(Value::as_str)
                    .map_or_else(|| error.to_string(), str::to_owned),
            });
        }
        Ok(document)
    }

    fn attachment_limits(&self) -> Result<AttachmentLimits, String> {
        let reply = self.require_json(
            attachments::SERVICE_NAME,
            attachments::METHOD_IMAGE_LIMITS,
            &json!({}),
        )?;
        let integer = |key: &str| reply.get(key).and_then(Value::as_u64).unwrap_or(0);
        Ok(AttachmentLimits {
            image_bytes: integer("maxImageBytes"),
            images_per_message: integer("maxImagesPerMessage"),
            message_image_bytes: integer("maxMessageImageBytes"),
            image_pixels: integer("maxImagePixels"),
            image_dimension: integer("maxImageDimension"),
        })
    }

    fn save_images(&self, images: &[SaveImage]) -> Result<Vec<ImageRef>, AttachmentFailure> {
        let inputs: Vec<Value> = images
            .iter()
            .map(|image| {
                json!({
                    "data": fr_wire::base64::encode_base64(&image.data),
                    "mediaType": image.media_type,
                    "name": image.name,
                })
            })
            .collect();
        let bytes = serde_json::to_vec(&json!({ "images": inputs })).map_err(|error| {
            AttachmentFailure {
                code: "INVALID_IMAGE".to_owned(),
                message: format!("save-images encode failed: {error}"),
            }
        })?;
        let reply = match self.link.require(
            attachments::SERVICE_NAME,
            attachments::METHOD_SAVE_IMAGES,
            &bytes,
        ) {
            Ok(reply) => reply,
            Err(error) => {
                if let Some(body) = host_error_body(&error)
                    && let Some(document) = body.get("attachmentError")
                {
                    return Err(AttachmentFailure {
                        code: document
                            .get("code")
                            .and_then(Value::as_str)
                            .unwrap_or("UNKNOWN")
                            .to_owned(),
                        message: document
                            .get("message")
                            .and_then(Value::as_str)
                            .unwrap_or_default()
                            .to_owned(),
                    });
                }
                return Err(AttachmentFailure {
                    code: "UNKNOWN".to_owned(),
                    message: error,
                });
            }
        };
        let document: Value =
            serde_json::from_slice(&reply).map_err(|error| AttachmentFailure {
                code: "UNKNOWN".to_owned(),
                message: format!("save-images reply decode failed: {error}"),
            })?;
        let refs = document
            .get("refs")
            .and_then(Value::as_array)
            .cloned()
            .unwrap_or_default();
        let mut parsed = Vec::with_capacity(refs.len());
        for reference in refs {
            let original_dimensions = reference
                .get("originalDimensions")
                .filter(|value| !value.is_null())
                .and_then(|value| {
                    Some((
                        u32::try_from(value.get("width")?.as_u64()?).ok()?,
                        u32::try_from(value.get("height")?.as_u64()?).ok()?,
                    ))
                });
            parsed.push(ImageRef {
                attachment_id: reference
                    .get("attachmentId")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                media_type: reference
                    .get("mediaType")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                bytes: reference.get("bytes").and_then(Value::as_u64).unwrap_or(0),
                width: u32::try_from(reference.get("width").and_then(Value::as_u64).unwrap_or(0))
                    .unwrap_or(0),
                height: u32::try_from(reference.get("height").and_then(Value::as_u64).unwrap_or(0))
                    .unwrap_or(0),
                original_dimensions,
            });
        }
        Ok(parsed)
    }

    fn llm_input_modalities(&self, provider: &str, model: &str) -> Result<Vec<String>, String> {
        let reply = self
            .require_json(
                llm::SERVICE_NAME,
                llm::METHOD_RESOLVE_MODEL_INFO,
                &json!({ "provider": provider, "model": model }),
            )
            .map_err(|detail| fr_wire::outbound::error_message(&detail))?;
        Ok(reply
            .get("inputModalities")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default())
    }

    fn subagents_root_of(&self, agent: &str) -> Result<String, SubagentFailure> {
        let bytes =
            serde_json::to_vec(&json!({ "agent": agent })).map_err(|error| SubagentFailure {
                code: "UNKNOWN".to_owned(),
                message: format!("rootOf encode failed: {error}"),
            })?;
        let reply =
            match self
                .link
                .require(subagents::SERVICE_NAME, subagents::METHOD_ROOT_OF, &bytes)
            {
                Ok(reply) => reply,
                Err(error) => {
                    let message = host_error_body(&error)
                        .and_then(|body| {
                            body.get("error").and_then(Value::as_str).map(str::to_owned)
                        })
                        .unwrap_or(error);
                    let code = message
                        .split_once(':')
                        .map_or("UNKNOWN", |(code, _)| code.trim())
                        .to_owned();
                    return Err(SubagentFailure { code, message });
                }
            };
        let document: Value = serde_json::from_slice(&reply).map_err(|error| SubagentFailure {
            code: "UNKNOWN".to_owned(),
            message: format!("rootOf reply decode failed: {error}"),
        })?;
        document
            .get("root")
            .and_then(Value::as_str)
            .map(str::to_owned)
            .ok_or_else(|| SubagentFailure {
                code: "UNKNOWN".to_owned(),
                message: "rootOf reply lacks root".to_owned(),
            })
    }

    fn set_agent_tools(&self, agent: &str, source: &str, names: &[String]) -> Result<(), String> {
        self.require_json(
            tools::SERVICE_NAME,
            tools::METHOD_SET_AGENT_TOOLS,
            &json!({ "agent": agent, "source": source, "names": names }),
        )
        .map(|_| ())
    }

    fn request_header_tools(&self, session: &str) -> Result<Vec<String>, String> {
        let reply = self.require_json(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_REQUEST_HEADER,
            &json!({ "id": session }),
        )?;
        Ok(reply
            .pointer("/header/tools")
            .and_then(Value::as_array)
            .map(|tools| {
                tools
                    .iter()
                    .filter_map(|tool| tool.get("name").and_then(Value::as_str))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default())
    }

    fn request_header_route(&self, session: &str) -> Result<Option<Route>, String> {
        let reply = self.require_json(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_REQUEST_HEADER,
            &json!({ "id": session }),
        )?;
        let config = reply.pointer("/header/config");
        let provider = config
            .and_then(|config| config.get("provider"))
            .and_then(Value::as_str);
        let model = config
            .and_then(|config| config.get("model"))
            .and_then(Value::as_str);
        Ok(provider.zip(model).map(|(provider, model)| Route {
            provider: provider.to_owned(),
            model: model.to_owned(),
        }))
    }

    fn live_agents(&self) -> Result<Vec<String>, String> {
        let reply = self.require_json(agent::SERVICE_NAME, agent::METHOD_LIST, &json!({}))?;
        Ok(reply
            .get("sessionIds")
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(Value::as_str)
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default())
    }
}
