//! The C-ABI dylib plugin shell (PRD 4.5): the `fr-attachment` artifact
//! surface over the dougong dynamic channel.
//!
//! Kernel-family edge: this module is the only `dougong-abi` consumer; the
//! rest of the crate stays a plain rlib housing the attachment contract,
//! normalization pipeline, and durable store.
//!
//! The shell provides the `attachments` service (2026-10-27 Q78-A; the
//! Q16b-1A durable-store face): the limits snapshot and the image
//! save the `read_image` tool consumes over the wire, over a store assembled
//! from the activation row (dsh `static Config`); an absent key falls back to
//! the deployment defaults (`FR_HOME`, then `~/.fly-rafter`). The binary
//! payload rides the shared base64 codec.

use crate::limits::AttachmentConfig;
use crate::local::LocalAttachmentStore;
use crate::store::SaveImageAttachment;
use dougong_abi::{ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_wire::services::attachments as face;

/// The provided service name this plugin offers (Q78-A `provide
/// attachments`).
pub const PROVIDED_SERVICE: &str = "attachments";

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-attachment";

/// The descriptor the loader consumes: the `attachments` service provided,
/// nothing else injected, one listener-less slice. The `llm` inject is
/// the 2026-11-22 file-consumption meter ruling: the D31 grant this
/// setup hands `llm` (the meter's file handle-text resolver reads
/// `attachments` `METHOD_FILE_HOST_PATH`; a static inject on fr-llm would
/// close the cycle fr-llm -> attachments -> fr-tools-builtin -> llm)
/// requires the target to be committed, and the declared inject is what
/// gates this setup on `llm`'s commit — a null-host activation (tests)
/// or an uncommitted target must not silently strip the meter's
/// resolver down to the no-path arm. The version is sourced from crate
/// metadata so it cannot drift from the artifact.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-attachment\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"attachments\"],\"inject\":[\"llm\"],\"listen\":{}}"
)
.as_bytes();

/// Serves one method invocation against the shell state: a pure
/// (JSON-in, JSON-out) function so the shell surface stays testable.
///
/// # Errors
///
/// Returns the failure text the host surfaces as `STATUS_FAILED`.
#[expect(
    clippy::too_many_lines,
    reason = "one arm per attachments wire method mirrors the service face; splitting the match would hide the selector correspondence"
)]
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    match method {
        face::METHOD_DESCRIBE => {
            let _ = payload;
            Ok(serde_json::to_vec(&serde_json::json!({
                "name": PLUGIN_NAME,
                "provides": PROVIDED_SERVICE,
                "abiVersion": ABI_VERSION,
            }))
            .unwrap_or_default())
        }
        face::METHOD_IMAGE_LIMITS => {
            let _ = payload;
            let limits = &state.store.image_limits;
            Ok(serde_json::to_vec(&serde_json::json!({
                "maxImageBytes": limits.max_image_bytes,
                "maxImagesPerMessage": limits.max_images_per_message,
                "maxMessageImageBytes": limits.max_message_image_bytes,
                "maxImagePixels": limits.max_image_pixels,
                "maxImageDimension": limits.max_image_dimension,
                "mediaTypes": limits.media_types,
            }))
            .map_err(|error| format!("limits reply encode failed: {error}"))?)
        }
        face::METHOD_SAVE_IMAGE => {
            let request: serde_json::Value = serde_json::from_slice(payload)
                .map_err(|error| format!("attachments payload must be JSON: {error}"))?;
            let data_text = request
                .get("data")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| "save-image payload requires data".to_owned())?;
            let data = fr_wire::base64::decode_base64(data_text)
                .map_err(|error| format!("save-image data must be base64: {error:?}"))?;
            let media_type: fr_wire::ImageMediaType = serde_json::from_value(
                request
                    .get("mediaType")
                    .cloned()
                    .ok_or_else(|| "save-image payload requires mediaType".to_owned())?,
            )
            .map_err(|error| format!("save-image mediaType must be a wire media type: {error}"))?;
            let name = request
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            let reference = state
                .store
                .save_image(&SaveImageAttachment {
                    data,
                    media_type,
                    name,
                })
                .map_err(|error| {
                    serde_json::json!({
                        "attachmentError": { "message": error.message(), "code": error.code() },
                    })
                    .to_string()
                })?;
            Ok(serde_json::to_vec(&reference)
                .map_err(|error| format!("save-image reply encode failed: {error}"))?)
        }
        face::METHOD_SAVE_IMAGES => {
            let request: serde_json::Value = serde_json::from_slice(payload)
                .map_err(|error| format!("attachments payload must be JSON: {error}"))?;
            let images = request
                .get("images")
                .and_then(serde_json::Value::as_array)
                .ok_or_else(|| "save-images payload requires images".to_owned())?;
            let mut inputs = Vec::with_capacity(images.len());
            for (index, image) in images.iter().enumerate() {
                let data_text = image
                    .get("data")
                    .and_then(serde_json::Value::as_str)
                    .ok_or_else(|| format!("save-images[{index}] requires data"))?;
                let data = fr_wire::base64::decode_base64(data_text).map_err(|error| {
                    format!("save-images[{index}] data must be base64: {error:?}")
                })?;
                let media_type: fr_wire::ImageMediaType = serde_json::from_value(
                    image
                        .get("mediaType")
                        .cloned()
                        .ok_or_else(|| format!("save-images[{index}] requires mediaType"))?,
                )
                .map_err(|error| {
                    format!("save-images[{index}] mediaType must be a wire media type: {error}")
                })?;
                let name = image
                    .get("name")
                    .and_then(serde_json::Value::as_str)
                    .map(str::to_owned);
                inputs.push(crate::store::SaveImageAttachment {
                    data,
                    media_type,
                    name,
                });
            }
            let references = state
                .store
                .save_images(&inputs)
                .map_err(|error| attachment_error_document(&error))?;
            Ok(
                serde_json::to_vec(&serde_json::json!({ "refs": references }))
                    .map_err(|error| format!("save-images reply encode failed: {error}"))?,
            )
        }
        face::METHOD_READ_IMAGE => {
            let request: serde_json::Value = serde_json::from_slice(payload)
                .map_err(|error| format!("attachments payload must be JSON: {error}"))?;
            let reference: fr_wire::ImageAttachmentRef = serde_json::from_value(
                request
                    .get("ref")
                    .cloned()
                    .ok_or_else(|| "read-image payload requires ref".to_owned())?,
            )
            .map_err(|error| {
                serde_json::json!({
                    "attachmentError": {
                        "message": format!("durable reference decode failed: {error}"),
                        "code": "ATTACHMENT_INVALID_REFERENCE",
                    },
                })
                .to_string()
            })?;
            let stored = state
                .store
                .read_image(&reference)
                .map_err(|error| attachment_error_document(&error))?;
            Ok(serde_json::to_vec(&serde_json::json!({
                "ref": stored.reference,
                "data": fr_wire::base64::encode_base64(&stored.data),
            }))
            .map_err(|error| format!("read-image reply encode failed: {error}"))?)
        }
        face::METHOD_IMAGE_HOST_PATH => {
            let request: serde_json::Value = serde_json::from_slice(payload)
                .map_err(|error| format!("attachments payload must be JSON: {error}"))?;
            let reference: fr_wire::ImageAttachmentRef = serde_json::from_value(
                request
                    .get("ref")
                    .cloned()
                    .ok_or_else(|| "image-host-path payload requires ref".to_owned())?,
            )
            .map_err(|error| {
                serde_json::json!({
                    "attachmentError": {
                        "message": format!("durable reference decode failed: {error}"),
                        "code": "ATTACHMENT_INVALID_REFERENCE",
                    },
                })
                .to_string()
            })?;
            let path = state.store.image_host_path(&reference).map_err(|error| {
                serde_json::json!({
                    "attachmentError": { "message": error.message(), "code": error.code() },
                })
                .to_string()
            })?;
            Ok(serde_json::to_vec(&serde_json::json!({
                "path": path,
            }))
            .map_err(|error| format!("image-host-path reply encode failed: {error}"))?)
        }
        face::METHOD_READ_IMAGE_REQUEST => {
            let request: serde_json::Value = serde_json::from_slice(payload)
                .map_err(|error| format!("attachments payload must be JSON: {error}"))?;
            let reference: fr_wire::ImageAttachmentRef = serde_json::from_value(
                request
                    .get("ref")
                    .cloned()
                    .ok_or_else(|| "read-image-request payload requires ref".to_owned())?,
            )
            .map_err(|error| {
                serde_json::json!({
                    "attachmentError": {
                        "message": format!("durable reference decode failed: {error}"),
                        "code": crate::error::INVALID_ATTACHMENT_REF_CODE,
                    },
                })
                .to_string()
            })?;
            let target = request
                .get("target")
                .and_then(serde_json::Value::as_object)
                .ok_or_else(|| "read-image-request payload requires target".to_owned())?;
            let width = target
                .get("width")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .ok_or_else(|| "read-image-request payload requires target.width".to_owned())?;
            let height = target
                .get("height")
                .and_then(serde_json::Value::as_u64)
                .and_then(|value| u32::try_from(value).ok())
                .ok_or_else(|| "read-image-request payload requires target.height".to_owned())?;
            let max_image_bytes = target
                .get("maxImageBytes")
                .and_then(serde_json::Value::as_u64)
                .ok_or_else(|| {
                    "read-image-request payload requires target.maxImageBytes".to_owned()
                })?;
            let image_target_bytes = target
                .get("imageTargetBytes")
                .and_then(serde_json::Value::as_u64)
                .ok_or_else(|| {
                    "read-image-request payload requires target.imageTargetBytes".to_owned()
                })?;
            let version = state
                .store
                .read_image_request(
                    &reference,
                    fr_llm::adapter::ImageRequestTarget {
                        width,
                        height,
                        max_image_bytes,
                        image_target_bytes,
                    },
                    None,
                )
                .map_err(|error| {
                    serde_json::json!({
                        "attachmentError": { "message": error.message(), "code": error.code() },
                    })
                    .to_string()
                })?;
            Ok(serde_json::to_vec(&serde_json::json!({
                "variantId": version.variant_id,
                "attachment": version.attachment,
                "data": fr_wire::base64::encode_base64(&version.data),
                "mediaType": version.media_type,
                "bytes": version.bytes,
                "width": version.width,
                "height": version.height,
                "hasAlpha": version.has_alpha,
            }))
            .map_err(|error| format!("read-image-request reply encode failed: {error}"))?)
        }
        face::METHOD_SAVE_FILE => {
            let request: serde_json::Value = serde_json::from_slice(payload)
                .map_err(|error| format!("attachments payload must be JSON: {error}"))?;
            let data_text = request
                .get("data")
                .and_then(serde_json::Value::as_str)
                .ok_or_else(|| "save-file payload requires data".to_owned())?;
            let data = fr_wire::base64::decode_base64(data_text)
                .map_err(|error| format!("save-file data must be base64: {error:?}"))?;
            let name = request
                .get("name")
                .and_then(serde_json::Value::as_str)
                .map(str::to_owned);
            let reference = state
                .store
                .save_file(&data, name.as_deref())
                .map_err(|error| attachment_error_document(&error))?;
            Ok(serde_json::to_vec(&reference)
                .map_err(|error| format!("save-file reply encode failed: {error}"))?)
        }
        face::METHOD_READ_FILE => {
            let request: serde_json::Value = serde_json::from_slice(payload)
                .map_err(|error| format!("attachments payload must be JSON: {error}"))?;
            let reference: fr_wire::FileAttachmentRef = serde_json::from_value(
                request
                    .get("ref")
                    .cloned()
                    .ok_or_else(|| "read-file payload requires ref".to_owned())?,
            )
            .map_err(|error| {
                serde_json::json!({
                    "attachmentError": {
                        "message": format!("durable reference decode failed: {error}"),
                        "code": "ATTACHMENT_INVALID_REFERENCE",
                    },
                })
                .to_string()
            })?;
            let data = state
                .store
                .read_file(&reference)
                .map_err(|error| attachment_error_document(&error))?;
            Ok(serde_json::to_vec(&serde_json::json!({
                "ref": reference,
                "data": fr_wire::base64::encode_base64(&data),
            }))
            .map_err(|error| format!("read-file reply encode failed: {error}"))?)
        }
        face::METHOD_FILE_HOST_PATH => {
            let request: serde_json::Value = serde_json::from_slice(payload)
                .map_err(|error| format!("attachments payload must be JSON: {error}"))?;
            let reference: fr_wire::FileAttachmentRef = serde_json::from_value(
                request
                    .get("ref")
                    .cloned()
                    .ok_or_else(|| "file-host-path payload requires ref".to_owned())?,
            )
            .map_err(|error| {
                serde_json::json!({
                    "attachmentError": {
                        "message": format!("durable reference decode failed: {error}"),
                        "code": "ATTACHMENT_INVALID_REFERENCE",
                    },
                })
                .to_string()
            })?;
            let path = state.store.file_host_path(&reference).map_err(|error| {
                serde_json::json!({
                    "attachmentError": { "message": error.message(), "code": error.code() },
                })
                .to_string()
            })?;
            Ok(serde_json::to_vec(&serde_json::json!({
                "path": path.to_string_lossy(),
            }))
            .map_err(|error| format!("file-host-path reply encode failed: {error}"))?)
        }
        _ => Err(format!("unknown fr-attachment method {method}")),
    }
}

/// Renders one attachment failure as the wire's error document text (the
/// save/read arms' shared carrier: the failure IS the reply body).
fn attachment_error_document(error: &crate::AttachmentError) -> String {
    serde_json::json!({
        "attachmentError": { "message": error.message(), "code": error.code() },
    })
    .to_string()
}

/// One activation row's config (dsh `static Config`): the store home and
/// the five admission limits.
///
/// Absent keys keep the deployment defaults, so an unpatched row behaves
/// exactly as before the channel existed. A row that names a key
/// outranks the defaults (PRD 6.1/6.3); the domain validation still
/// runs, so a row the rail accepts but the store refuses declines the
/// activation.
fn parse_row_config(bytes: &[u8]) -> Result<AttachmentConfig, String> {
    let value: serde_json::Value = if bytes.is_empty() {
        serde_json::Value::Null
    } else {
        serde_json::from_slice(bytes).map_err(|error| format!("fr-attachment config: {error}"))?
    };
    let mut config = AttachmentConfig::with_defaults();
    if value.is_null() {
        return Ok(config);
    }
    // A declared key with the wrong shape refuses; an undeclared key is
    // the assembly rail's business (the closed-object gate).
    let integer = |key: &str| -> Result<Option<i64>, String> {
        match value.get(key) {
            None | Some(serde_json::Value::Null) => Ok(None),
            Some(serde_json::Value::Number(number)) => number
                .as_i64()
                .map(Some)
                .ok_or_else(|| format!("fr-attachment config: {key} must be an integer")),
            Some(_) => Err(format!("fr-attachment config: {key} must be an integer")),
        }
    };
    let home = match value.get("home") {
        None | Some(serde_json::Value::Null) => None,
        Some(serde_json::Value::String(text)) => Some(text.clone()),
        Some(_) => return Err("fr-attachment config: home must be a string".to_owned()),
    };
    let unsigned = |key: &str, current: u64| -> Result<u64, String> {
        match integer(key)? {
            None => Ok(current),
            Some(value) if value >= 0 => Ok(u64::try_from(value).unwrap_or(u64::MAX)),
            Some(_) => Err(format!("fr-attachment config: {key} must be non-negative")),
        }
    };
    config.home = home;
    config.max_image_bytes = unsigned("max-image-bytes", config.max_image_bytes)?;
    config.max_images_per_message =
        unsigned("max-images-per-message", config.max_images_per_message)?;
    config.max_message_image_bytes =
        unsigned("max-message-image-bytes", config.max_message_image_bytes)?;
    config.max_image_pixels = unsigned("max-image-pixels", config.max_image_pixels)?;
    let dimension = unsigned("max-image-dimension", u64::from(config.max_image_dimension))?;
    config.max_image_dimension = u32::try_from(dimension).map_err(|error| {
        format!("fr-attachment config: max-image-dimension exceeds 32 bits: {error}")
    })?;
    let pixels = unsigned(
        "normalized-image-max-pixels",
        u64::from(config.normalized_image_max_pixels),
    )?;
    config.normalized_image_max_pixels = u32::try_from(pixels).map_err(|error| {
        format!("fr-attachment config: normalized-image-max-pixels exceeds 32 bits: {error}")
    })?;
    let long_edge = unsigned(
        "normalized-image-max-dimension",
        u64::from(config.normalized_image_max_dimension),
    )?;
    config.normalized_image_max_dimension = u32::try_from(long_edge).map_err(|error| {
        format!("fr-attachment config: normalized-image-max-dimension exceeds 32 bits: {error}")
    })?;
    config.normalized_image_max_bytes = unsigned(
        "normalized-image-max-bytes",
        config.normalized_image_max_bytes,
    )?;
    let concurrency = unsigned(
        "image-compression-concurrency",
        u64::try_from(config.image_compression_concurrency).unwrap_or(u64::MAX),
    )?;
    config.image_compression_concurrency = usize::try_from(concurrency).map_err(|error| {
        format!(
            "fr-attachment config: image-compression-concurrency exceeds the platform integer width: {error}"
        )
    })?;
    let number = |key: &str, current: f64| -> Result<f64, String> {
        match value.get(key) {
            None | Some(serde_json::Value::Null) => Ok(current),
            Some(serde_json::Value::Number(raw)) => raw
                .as_f64()
                .ok_or_else(|| format!("fr-attachment config: {key} must be a number")),
            Some(_) => Err(format!("fr-attachment config: {key} must be a number")),
        }
    };
    config.request_image_min_shrink_factor = number(
        "request-image-min-shrink-factor",
        config.request_image_min_shrink_factor,
    )?;
    config.request_image_byte_headroom = number(
        "request-image-byte-headroom",
        config.request_image_byte_headroom,
    )?;
    Ok(config)
}

/// The shell state: the durable store assembled at activation.
pub struct ShellState {
    store: LocalAttachmentStore,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState").finish_non_exhaustive()
    }
}

impl ShellState {
    /// Assembles the state over the deployment defaults (the config
    /// section rides fr-config when the runtime-registry slice wires
    /// the loader document).
    ///
    /// # Errors
    ///
    /// The store configuration validation failure.
    pub fn new() -> Result<Self, String> {
        let config = AttachmentConfig::with_defaults();
        Self::with_config(&config)
    }

    /// Assembles the state over an explicit config (the test seam): the
    /// store home rides `config.home`, so an injected temporary home keeps
    /// tests off the deployment default (`FR_HOME` / `~/.fly-rafter`) —
    /// the ambient environment stays unread.
    ///
    /// # Errors
    ///
    /// The store configuration validation failure.
    pub fn with_config(config: &AttachmentConfig) -> Result<Self, String> {
        Ok(Self {
            store: LocalAttachmentStore::new(config)?,
        })
    }

    /// The hosted store (tests drive it directly).
    #[must_use]
    pub const fn store(&self) -> &LocalAttachmentStore {
        &self.store
    }
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

// ABI v3 hands the outbound `HostExports` vtable here. This shell consumes
// no outbound capability in this slice, so the pointer is dropped
// unstashed: per the export-table contract it is valid for this call only,
// and copying it would extend its lifetime toward the documented UB window
// past `teardown`.
unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for
        // this call; absent config arrives as null.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let Ok(config_value) = serde_json::from_slice::<serde_json::Value>(config_bytes) else {
        return std::ptr::null_mut();
    };
    if fr_schema::validate_plugin_config("fr-attachment", &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Ok(config) = parse_row_config(config_bytes) else {
        // A row the rail accepts but the reader cannot honour declines
        // the activation fail-closed.
        return std::ptr::null_mut();
    };
    let Ok(state) = ShellState::with_config(&config) else {
        // Decline activation: a store that cannot validate its
        // configuration must not exist half-wired.
        return std::ptr::null_mut();
    };
    // The 2026-11-22 file-consumption meter ruling: fr-llm's
    // file_request_text resolver (the dsh `fileRequestText` face behind
    // the token meter) requires `attachments` METHOD_FILE_HOST_PATH at
    // request time, but a static inject on fr-llm would close the
    // declaration cycle fr-llm -> attachments -> ... (fr-tools-builtin
    // provides `fs` and injects `llm`), parking both activations. The
    // capability rides the D31 grant from this activation — the only
    // owner of the `attachments` name (the kernel refuses granting a
    // service outside the granter's provide list). The timing holds:
    // this crate is committed before its setup body runs, and the
    // providers' `grant(llm, face)` calls (fr-llm-deepseek
    // plugin_shell.rs:346) prove the `llm` activation commits when the
    // inject chain reaches this crate. A refused grant refuses the
    // activation loudly (stderr; the kernel has no refusal-text channel
    // for a null setup) because fr-llm would fold every refused require
    // to the no-path arm invisibly — pricing silently drifting from
    // dispatch is worse than a boot failure.
    if !host.is_null() {
        // SAFETY: the vtable contract guarantees the `host` pointer is
        // valid for this setup call and copy-by-value is the sanctioned
        // pattern (dylib-plugin.md); both service names are valid UTF-8
        // `&'static str` constants, read for their lengths inside the call.
        let exports = unsafe { *host };
        // SAFETY: the grant entry follows the same outbound vtable
        // contract as the require arm (both names are `'static` UTF-8
        // constants; the copied vtable is live for this setup call per
        // the export-table contract).
        let grant_status = unsafe {
            (exports.grant)(
                exports.host_handle,
                fr_wire::services::llm::SERVICE_NAME.as_ptr(),
                fr_wire::services::llm::SERVICE_NAME.len(),
                fr_wire::services::attachments::SERVICE_NAME.as_ptr(),
                fr_wire::services::attachments::SERVICE_NAME.len(),
            )
        };
        if grant_status != STATUS_OK {
            eprintln!(
                "fr-attachment: fr-llm attachments grant refused with host status {grant_status}"
            );
            return std::ptr::null_mut();
        }
    }
    Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>()
}

unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // The host contract delivers `in_data` valid for `in_len` readable
    // bytes; an empty payload arrives as null/0 and never dereferences the
    // pointer, which `from_raw_parts` requires non-null even for a
    // zero-length slice.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid for
        // `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`, which the host never overlaps with a call.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let reply = match dispatch(state, method, payload) {
        Ok(reply) => reply,
        Err(message) => {
            let body = serde_json::json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

const unsafe extern "C" fn on_event(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    // No listeners are declared; the descriptor's listen map stays empty,
    // so the host never routes events here.
    STATUS_FAILED
}

const unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    drop(unsafe { Box::from_raw(handle.cast::<ShellState>()) });
}

mod export;

#[cfg(test)]
mod tests {
    use super::{PLUGIN_NAME, ShellState, dispatch};
    use fr_wire::services::attachments as face;

    /// One self-deleting temporary home (the local.rs `Scratch` twin):
    /// every test store roots under here, never under the deployment
    /// default — ambient `FR_HOME` stays unread.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir = std::env::temp_dir().join(format!(
                "fr-attachment-shell-{tag}-{}-{}",
                std::process::id(),
                crate::request_image_pipeline::random_hex_suffix()
            ));
            std::fs::create_dir_all(&dir).expect("scratch dir creates");
            Self(dir)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The isolated test state: an explicit config roots the store under
    /// the scratch home regardless of the process environment.
    fn state() -> (ShellState, Scratch) {
        let scratch = Scratch::new("state");
        let config = super::AttachmentConfig {
            home: Some(scratch.0.to_string_lossy().into_owned()),
            ..super::AttachmentConfig::with_defaults()
        };
        (ShellState::with_config(&config).expect("builds"), scratch)
    }

    /// The activation row outranks the deployment defaults. The
    /// regression this pins: the shell validated the row and then built
    /// the store from `AttachmentConfig::with_defaults()`, so a user's
    /// `max-image-bytes: 1048576` left the 20 MiB gate in force.
    #[test]
    fn the_row_config_reaches_the_store_limits() {
        let scratch = Scratch::new("row-limits");
        let payload = serde_json::json!({
            "home": scratch.0.to_string_lossy(),
            "max-image-bytes": 1_048_576_i64,
            "max-images-per-message": 2_i64,
        });
        let bytes = serde_json::to_vec(&payload).expect("config bytes");
        // SAFETY: setup reads only the config bytes for this call; the
        // scratch home is the only side effect it derives.
        let handle = unsafe { super::setup(std::ptr::null(), bytes.as_ptr(), bytes.len()) };
        assert!(!handle.is_null(), "the row activates");
        // SAFETY: the handle came from the setup call above and is torn
        // down exactly once.
        let state = unsafe { &*(handle.cast::<ShellState>()) };
        let limits = state.store().image_limits.clone();
        // SAFETY: same handle, torn down once, after the read above.
        unsafe { super::teardown(handle) };
        assert_eq!(limits.max_image_bytes, 1_048_576);
        assert_eq!(limits.max_images_per_message, 2);
    }

    /// An absent key keeps the deployment default; a malformed value
    /// refuses instead of silently falling back.
    #[test]
    fn an_absent_row_key_keeps_the_deployment_defaults() {
        let row = super::parse_row_config(b"{}").expect("empty row");
        assert_eq!(row, super::AttachmentConfig::with_defaults());
        assert!(
            super::parse_row_config(br#"{"max-image-bytes":"big"}"#).is_err(),
            "a non-integer limit refuses"
        );
        assert!(
            super::parse_row_config(br#"{"home":7}"#).is_err(),
            "a non-string home refuses"
        );
        // The domain validation still gates the activation: zero is
        // schema-legal (>=1 is the rail bound) but store-illegal.
        let zero = super::parse_row_config(br#"{"max-image-bytes":0}"#).expect("parses");
        assert!(
            ShellState::with_config(&zero).is_err(),
            "the store refuses a zero limit"
        );
    }

    /// The isolation pin: the injected home owns every write — the
    /// resolved object path sits under the scratch home, so the ambient
    /// `FR_HOME` / `~/.fly-rafter` deployment default stays untouched no
    /// matter what the process environment holds.
    #[test]
    fn injected_home_keeps_the_store_off_the_deployment_default() {
        let (service, home) = state();
        let payload = serde_json::json!({
            "data": fr_wire::base64::encode_base64(&tiny_png(4, 3, 31)),
            "mediaType": "image/png",
            "name": "isolation.png",
        });
        let saved = dispatch(
            &service,
            face::METHOD_SAVE_IMAGE,
            serde_json::to_vec(&payload).expect("encodes").as_slice(),
        )
        .expect("saves");
        let saved: serde_json::Value = serde_json::from_slice(&saved).expect("json");
        let reply = dispatch(
            &service,
            face::METHOD_IMAGE_HOST_PATH,
            serde_json::to_vec(&serde_json::json!({ "ref": saved }))
                .expect("encodes")
                .as_slice(),
        )
        .expect("resolves");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        let path = std::path::Path::new(reply["path"].as_str().expect("path"));
        assert!(
            path.starts_with(&home.0),
            "the object lives under the injected home: {path:?}"
        );
    }

    #[test]
    fn describe_reports_the_shell_metadata() {
        let reply = dispatch(&state().0, face::METHOD_DESCRIBE, b"{}").expect("describe");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["name"], PLUGIN_NAME);
        assert_eq!(reply["provides"], "attachments");
        assert_eq!(reply["abiVersion"], dougong_abi::ABI_VERSION);
    }

    #[test]
    fn unknown_methods_fail_with_text() {
        assert!(
            dispatch(&state().0, 11, b"{}")
                .expect_err("unknown method")
                .contains("unknown fr-attachment method 11")
        );
    }

    #[test]
    fn image_limits_replies_the_deployment_snapshot() {
        let reply = dispatch(&state().0, face::METHOD_IMAGE_LIMITS, b"{}").expect("limits");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["maxImageBytes"], 20 * 1024 * 1024);
        assert_eq!(reply["maxImagesPerMessage"], 20);
        assert_eq!(reply["maxImageDimension"], 8192);
        assert_eq!(
            reply["mediaTypes"],
            serde_json::json!(["image/png", "image/jpeg", "image/webp", "image/gif"])
        );
    }

    #[test]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the test raster is 4x3, far below one byte per channel"
    )]
    fn save_image_round_trips_a_tiny_png() {
        let pixels = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(4, 3, |x, y| {
            image::Rgb([x as u8, y as u8, 7])
        }));
        let mut bytes = Vec::new();
        pixels
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("encodes");
        let payload = serde_json::json!({
            "data": fr_wire::base64::encode_base64(&bytes),
            "mediaType": "image/png",
            "name": "shot.png",
        });
        let reply = dispatch(
            &state().0,
            face::METHOD_SAVE_IMAGE,
            serde_json::to_vec(&payload).expect("encodes").as_slice(),
        )
        .expect("saves");
        let reference: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reference["mediaType"], "image/png");
        assert_eq!(reference["width"], 4);
        assert_eq!(reference["height"], 3);
        assert_eq!(reference["name"], "shot.png");
        assert_eq!(
            reference["attachmentId"]
                .as_str()
                .expect("id")
                .chars()
                .count(),
            71,
            "sha256: plus 64 hex"
        );
    }

    /// Builds one tiny PNG of the given dimensions and color seed.
    fn tiny_png(width: u32, height: u32, seed: u8) -> Vec<u8> {
        let pixels =
            image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(width, height, |x, y| {
                image::Rgb([
                    u8::try_from(x % 256).unwrap_or(0),
                    u8::try_from(y % 256).unwrap_or(0),
                    seed,
                ])
            }));
        let mut bytes = Vec::new();
        pixels
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("encodes");
        bytes
    }

    /// The batch arm validates every member before publishing any
    /// (dsh `saveImages`): an invalid member fails the whole batch, and a
    /// valid batch answers the ordered references.
    #[test]
    fn save_images_is_all_or_nothing() {
        let (service, _home) = state();
        let valid = fr_wire::base64::encode_base64(&tiny_png(4, 3, 11));
        let invalid = fr_wire::base64::encode_base64(b"not an image");
        let bad = serde_json::json!({
            "images": [
                { "data": valid, "mediaType": "image/png", "name": "a.png" },
                { "data": invalid, "mediaType": "image/png", "name": "b.png" }
            ]
        });
        let body = dispatch(
            &service,
            face::METHOD_SAVE_IMAGES,
            serde_json::to_vec(&bad).expect("encodes").as_slice(),
        )
        .expect_err("invalid member refuses");
        let parsed: serde_json::Value = serde_json::from_str(&body).expect("json");
        assert_eq!(parsed["attachmentError"]["code"], "INVALID_IMAGE");

        let good = serde_json::json!({
            "images": [
                { "data": valid, "mediaType": "image/png", "name": "a.png" },
                { "data": fr_wire::base64::encode_base64(&tiny_png(5, 2, 12)), "mediaType": "image/png", "name": "b.png" }
            ]
        });
        let reply = dispatch(
            &service,
            face::METHOD_SAVE_IMAGES,
            serde_json::to_vec(&good).expect("encodes").as_slice(),
        )
        .expect("saves");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        let refs = reply["refs"].as_array().expect("refs");
        assert_eq!(refs.len(), 2);
        assert_eq!(refs[0]["name"], "a.png");
        assert_eq!(refs[1]["width"], 5);
    }

    /// The request-image projection (dsh `readImageRequest`): the stored
    /// normalized image is re-encoded under one route target and the reply
    /// carries every field the provider adapter decodes.
    #[test]
    fn read_image_request_projects_the_route_target() {
        let (service, _home) = state();
        let saved = dispatch(
            &service,
            face::METHOD_SAVE_IMAGE,
            serde_json::to_vec(&serde_json::json!({
                "data": fr_wire::base64::encode_base64(&tiny_png(4, 3, 21)),
                "mediaType": "image/png",
                "name": "shot.png",
            }))
            .expect("encodes")
            .as_slice(),
        )
        .expect("saves");
        let reference: serde_json::Value = serde_json::from_slice(&saved).expect("json");
        let reply = dispatch(
            &service,
            face::METHOD_READ_IMAGE_REQUEST,
            serde_json::to_vec(&serde_json::json!({
                "ref": reference,
                "target": { "width": 4, "height": 3, "maxImageBytes": 1024 * 1024, "imageTargetBytes": 1024 * 1024 },
            }))
            .expect("encodes")
            .as_slice(),
        )
        .expect("projects");
        let document: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert!(
            document["variantId"]
                .as_str()
                .is_some_and(|id| id.starts_with("sha256:")),
            "{document}"
        );
        assert_eq!(
            document["attachment"]["attachmentId"],
            reference["attachmentId"]
        );
        assert_eq!(document["mediaType"], "image/png");
        assert_eq!(document["width"], 4);
        assert_eq!(document["height"], 3);
        assert!(
            document["bytes"].as_u64().is_some_and(|bytes| bytes > 0),
            "{document}"
        );
        let bytes = fr_wire::base64::decode_base64(document["data"].as_str().expect("data"))
            .expect("base64");
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    /// The read arm replays the stored normalized bytes and their durable
    /// reference (the dsh `readImage`; the ACP assistant-image path).
    #[test]
    fn read_image_round_trips_the_stored_bytes() {
        let (service, _home) = state();
        let payload = serde_json::json!({
            "data": fr_wire::base64::encode_base64(&tiny_png(4, 3, 21)),
            "mediaType": "image/png",
            "name": "shot.png",
        });
        let saved = dispatch(
            &service,
            face::METHOD_SAVE_IMAGE,
            serde_json::to_vec(&payload).expect("encodes").as_slice(),
        )
        .expect("saves");
        let reference: serde_json::Value = serde_json::from_slice(&saved).expect("json");
        let read = dispatch(
            &service,
            face::METHOD_READ_IMAGE,
            serde_json::to_vec(&serde_json::json!({ "ref": reference }))
                .expect("encodes")
                .as_slice(),
        )
        .expect("reads");
        let read: serde_json::Value = serde_json::from_slice(&read).expect("json");
        assert_eq!(read["ref"]["attachmentId"], reference["attachmentId"]);
        let bytes =
            fr_wire::base64::decode_base64(read["data"].as_str().expect("data")).expect("base64");
        assert!(bytes.starts_with(b"\x89PNG\r\n\x1a\n"));
    }

    #[test]
    fn save_image_maps_the_attachment_error_to_the_document() {
        let payload = serde_json::json!({
            "data": fr_wire::base64::encode_base64(b"not an image"),
            "mediaType": "image/png",
        });
        let body = dispatch(
            &state().0,
            face::METHOD_SAVE_IMAGE,
            serde_json::to_vec(&payload).expect("encodes").as_slice(),
        )
        .expect_err("refuses");
        let parsed: serde_json::Value = serde_json::from_str(&body).expect("json");
        assert_eq!(parsed["attachmentError"]["code"], "INVALID_IMAGE");
    }

    /// The host-path face resolves the stored normalized object path for
    /// one saved reference and refuses an invalid one (the dsh
    /// `imageHostPath` pair).
    #[test]
    #[expect(
        clippy::cast_possible_truncation,
        reason = "the test raster is 4x3, far below one byte per channel"
    )]
    fn image_host_path_resolves_and_refuses() {
        let pixels = image::DynamicImage::ImageRgb8(image::RgbImage::from_fn(4, 3, |x, y| {
            image::Rgb([x as u8, y as u8, 9])
        }));
        let mut bytes = Vec::new();
        pixels
            .write_to(
                &mut std::io::Cursor::new(&mut bytes),
                image::ImageFormat::Png,
            )
            .expect("encodes");
        let (service, _home) = state();
        let saved = dispatch(
            &service,
            face::METHOD_SAVE_IMAGE,
            serde_json::to_vec(&serde_json::json!({
                "data": fr_wire::base64::encode_base64(&bytes),
                "mediaType": "image/png",
            }))
            .expect("encodes")
            .as_slice(),
        )
        .expect("saves");
        let saved: serde_json::Value = serde_json::from_slice(&saved).expect("json");

        let reply = dispatch(
            &service,
            face::METHOD_IMAGE_HOST_PATH,
            serde_json::to_vec(&serde_json::json!({ "ref": saved }))
                .expect("encodes")
                .as_slice(),
        )
        .expect("resolves");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        let path = reply["path"].as_str().expect("path");
        let id = saved["attachmentId"].as_str().expect("id");
        let hash = id.strip_prefix("sha256:").expect("sha256 id");
        assert!(
            path.ends_with(&format!("objects/{}/{}", &hash[..2], hash)),
            "content-addressed layout: {path}"
        );

        let body = dispatch(
            &service,
            face::METHOD_IMAGE_HOST_PATH,
            serde_json::to_vec(&serde_json::json!({
                "ref": {"attachmentId": "sha256:nope", "mediaType": "image/png", "width": 1, "height": 1},
            }))
            .expect("encodes")
            .as_slice(),
        )
        .expect_err("refuses");
        let parsed: serde_json::Value = serde_json::from_str(&body).expect("json");
        assert_eq!(
            parsed["attachmentError"]["code"],
            "ATTACHMENT_INVALID_REFERENCE"
        );
    }

    /// The file read arm replays the stored bytes with their durable
    /// reference (the dsh `readFileStream` terminal verification; the
    /// session-log export's attachment collection).
    #[test]
    fn read_file_round_trips_the_stored_bytes() {
        let (service, _home) = state();
        let saved = dispatch(
            &service,
            face::METHOD_SAVE_FILE,
            serde_json::to_vec(&serde_json::json!({
                "data": fr_wire::base64::encode_base64(b"line one\nline two\n"),
                "name": "notes.txt",
            }))
            .expect("encodes")
            .as_slice(),
        )
        .expect("saves");
        let reference: serde_json::Value = serde_json::from_slice(&saved).expect("json");
        assert_eq!(reference["name"], "notes.txt");
        let read = dispatch(
            &service,
            face::METHOD_READ_FILE,
            serde_json::to_vec(&serde_json::json!({ "ref": reference }))
                .expect("encodes")
                .as_slice(),
        )
        .expect("reads");
        let read: serde_json::Value = serde_json::from_slice(&read).expect("json");
        assert_eq!(read["ref"]["attachmentId"], reference["attachmentId"]);
        let bytes =
            fr_wire::base64::decode_base64(read["data"].as_str().expect("data")).expect("base64");
        assert_eq!(bytes, b"line one\nline two\n");
    }

    /// A reference naming a digest with no stored object refuses instead
    /// of answering empty bytes: an export that cannot read an attachment
    /// must fail loudly rather than write a silently short archive entry.
    #[test]
    fn read_file_refuses_a_missing_object() {
        let (service, _home) = state();
        let absent = serde_json::json!({
            "attachmentId": format!("sha256:{}", "0".repeat(64)),
            "name": "absent.bin",
            "bytes": 7,
        });
        let body = dispatch(
            &service,
            face::METHOD_READ_FILE,
            serde_json::to_vec(&serde_json::json!({ "ref": absent }))
                .expect("encodes")
                .as_slice(),
        )
        .expect_err("refuses");
        let parsed: serde_json::Value = serde_json::from_str(&body).expect("json");
        assert_eq!(parsed["attachmentError"]["code"], "ATTACHMENT_NOT_FOUND");
    }

    #[test]
    fn descriptor_declares_the_provided_service() {
        // Parses the shipped `DESCRIPTOR` constant itself, so any drift (for
        // example a stale embedded version) fails this test.
        let parsed: serde_json::Value = serde_json::from_slice(super::DESCRIPTOR).expect("json");
        assert_eq!(parsed["name"], PLUGIN_NAME);
        assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(parsed["provide"], serde_json::json!(["attachments"]));
        // The `llm` inject gates this setup on the target's commit so the
        // D31 grant (attachments -> llm, the meter resolver's capability)
        // never races an uncommitted target (the 2026-11-22 ruling; the
        // declaration adds no cycle — fr-llm injects nothing).
        assert_eq!(parsed["inject"], serde_json::json!(["llm"]));
        assert_eq!(parsed["listen"], serde_json::json!({}));
    }

    /// The file host-path face resolves the stored verbatim object's path
    /// for one saved reference and refuses an unknown one (the dsh
    /// `fileHostPath` pair behind the file-consumption projection).
    #[test]
    fn file_host_path_resolves_and_refuses() {
        let (service, home) = state();
        let saved = dispatch(
            &service,
            face::METHOD_SAVE_FILE,
            serde_json::to_vec(&serde_json::json!({
                "data": fr_wire::base64::encode_base64(b"handle text source\n"),
                "name": "notes.txt",
            }))
            .expect("encodes")
            .as_slice(),
        )
        .expect("saves");
        let reference: serde_json::Value = serde_json::from_slice(&saved).expect("json");

        let reply = dispatch(
            &service,
            face::METHOD_FILE_HOST_PATH,
            serde_json::to_vec(&serde_json::json!({ "ref": reference }))
                .expect("encodes")
                .as_slice(),
        )
        .expect("resolves");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        let path = reply["path"].as_str().expect("path");
        let id = reference["attachmentId"].as_str().expect("id");
        let hash = id.strip_prefix("sha256:").expect("sha256 id");
        assert!(
            path.contains(home.0.to_str().expect("utf-8 home")),
            "the resolved path stays under the injected home: {path}"
        );
        assert!(
            path.ends_with(&format!(
                "files/{}/{}/{}",
                &hash[..2],
                hash,
                reference["name"].as_str().expect("name")
            )),
            "content-addressed file layout: {path}"
        );

        let body = dispatch(
            &service,
            face::METHOD_FILE_HOST_PATH,
            serde_json::to_vec(&serde_json::json!({
                "ref": {
                    "attachmentId": format!("sha256:{}", "1".repeat(64)),
                    "name": "absent.bin",
                    "bytes": 7,
                },
            }))
            .expect("encodes")
            .as_slice(),
        )
        .expect_err("refuses");
        let parsed: serde_json::Value = serde_json::from_str(&body).expect("json");
        assert_eq!(parsed["attachmentError"]["code"], "ATTACHMENT_NOT_FOUND");
    }

    /// The local selector equals the fr-wire table (the owner-side
    /// equivalence pin; a drifted method number would silently answer the
    /// wrong arm on the wire).
    #[test]
    fn file_host_path_selector_equals_the_wire_table() {
        assert_eq!(
            face::METHOD_FILE_HOST_PATH,
            fr_wire::services::attachments::METHOD_FILE_HOST_PATH
        );
        assert_eq!(face::METHOD_FILE_HOST_PATH, 9);
    }
}
// Rust guideline compliant 2026-10-27
