// Rust guideline compliant 2026-12-30
//! The C-ABI dylib shell for the `officeKit` provider (dsh
//! `office-kit/src/index.ts` 1:1).

use std::ffi::c_void;
use std::sync::Arc;

use dougong_abi::{ABI_VERSION, HostExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out};
use fr_host_link::HostLink;
use fr_wire::services::office_kit;
use serde_json::{Value, json};

use crate::config::resolve_config;
use crate::error::{OfficeKitError, WireError};
use crate::fs_seam::{FsSeam, WireFs};
use crate::kit::{
    ConversionRequest, ConvertRequest, OfficeKit, OutputTarget, RecalculationRequest,
    RenderImagesRequest,
};
use crate::types::{DocumentRenderer, OfficeKitPriority, OfficeSource};

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-office-kit";

/// The `session/disposed` listener id.
pub const EV_SESSION_DISPOSED: u32 = 1;

/// The descriptor the loader consumes.
fn descriptor_json() -> String {
    json!({
        "name": PLUGIN_NAME,
        "version": env!("CARGO_PKG_VERSION"),
        "provide": [office_kit::SERVICE_NAME],
        "inject": ["fs"],
        "listen": {"session/disposed": 1},
    })
    .to_string()
}

/// The per-activation shell state.
pub struct ShellState {
    kit: OfficeKit,
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState")
            .field("kit", &self.kit)
            .finish_non_exhaustive()
    }
}

impl ShellState {
    /// Builds the shell over one configuration and fs seam.
    #[must_use]
    pub const fn new(kit: OfficeKit) -> Self {
        Self { kit }
    }

    /// The hosted provider (tests drive the dispatch face).
    #[must_use]
    pub const fn kit(&self) -> &OfficeKit {
        &self.kit
    }
}

/// Writes one activation refusal where an operator can read it.
fn report_setup_failure(message: &str) {
    use std::io::Write as _;
    let _ = writeln!(std::io::stderr(), "fr: {PLUGIN_NAME}: {message}");
}

pub unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: host buffer contract.
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    let text = descriptor_json();
    // SAFETY: host buffer contract.
    if unsafe { write_out(text.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut c_void {
    if host.is_null() {
        report_setup_failure("setup requires a host vtable");
        return std::ptr::null_mut();
    }
    let config_bytes: &[u8] = if config.is_null() || config_len == 0 {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable for this call.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let value: Value = match serde_json::from_slice(config_bytes) {
        Ok(value) => value,
        Err(error) => {
            report_setup_failure(&format!("config decode failed: {error}"));
            return std::ptr::null_mut();
        }
    };
    if let Err(error) = fr_schema::validate_plugin_config(PLUGIN_NAME, &value) {
        report_setup_failure(&error);
        return std::ptr::null_mut();
    }
    let normalized = if value.is_null() { json!({}) } else { value };
    let config = match resolve_config(&normalized) {
        Ok(config) => config,
        Err(error) => {
            report_setup_failure(&error);
            return std::ptr::null_mut();
        }
    };
    // SAFETY: the vtable pointer is valid for this call; the copy stays
    // callable until teardown returns.
    let link = HostLink::new(unsafe { *host });
    let fs: Arc<dyn FsSeam> = Arc::new(WireFs::new(link));
    let kit = OfficeKit::new(config, fs);
    Box::into_raw(Box::new(ShellState::new(kit))).cast::<c_void>()
}

fn decode(payload: &[u8], method: &str) -> Result<Value, String> {
    if payload.is_empty() {
        return Ok(json!({}));
    }
    serde_json::from_slice(payload)
        .map_err(|error| format!("{PLUGIN_NAME} {method} payload must be JSON: {error}"))
}

fn require_str<'a>(request: &'a Value, field: &str, method: &str) -> Result<&'a str, String> {
    request
        .get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| format!("{PLUGIN_NAME} {method} requires {field}"))
}

fn require_u64(request: &Value, field: &str, method: &str) -> Result<u64, String> {
    request
        .get(field)
        .and_then(Value::as_u64)
        .ok_or_else(|| format!("{PLUGIN_NAME} {method} requires {field}"))
}

fn source_from(request: &Value, method: &str) -> Result<OfficeSource, String> {
    let source = request
        .get("source")
        .ok_or_else(|| format!("{PLUGIN_NAME} {method} requires source"))?;
    serde_json::from_value(source.clone())
        .map_err(|error| format!("{PLUGIN_NAME} {method} source decode failed: {error}"))
}

fn priority_from(request: &Value, method: &str) -> Result<OfficeKitPriority, String> {
    let word = require_str(request, "priority", method)?;
    OfficeKitPriority::parse(word)
        .ok_or_else(|| format!("{PLUGIN_NAME} {method} priority must be foreground or background"))
}

fn output_from(request: &Value, method: &str) -> Result<OutputTarget, String> {
    let output = request
        .get("output")
        .ok_or_else(|| format!("{PLUGIN_NAME} {method} requires output"))?;
    Ok(OutputTarget {
        owner: require_str(output, "owner", method)?.to_owned(),
        name: require_str(output, "name", method)?.to_owned(),
    })
}

fn optional_string(request: &Value, field: &str) -> Option<String> {
    request
        .get(field)
        .and_then(Value::as_str)
        .map(str::to_owned)
}

fn convert_reply(state: &ShellState, payload: &[u8]) -> Result<Value, String> {
    let request = decode(payload, "convert")?;
    let extension = require_str(&request, "extension", "convert")?.to_owned();
    let priority = priority_from(&request, "convert")?;
    let source = source_from(&request, "convert")?;
    Ok(
        match state.kit.convert(ConvertRequest {
            extension,
            priority,
            source,
        }) {
            Ok(result) => json!({
                "pdf": fr_wire::base64::encode_base64(&result.pdf),
                "missingFonts": result.missing_fonts,
                "cacheKey": result.cache_key,
                "generation": result.generation,
            }),
            Err(error) => error.envelope(),
        },
    )
}

fn render_images_reply(state: &ShellState, payload: &[u8]) -> Result<Value, String> {
    let request = decode(payload, "renderImages")?;
    let extension = require_str(&request, "extension", "renderImages")?.to_owned();
    let source = source_from(&request, "renderImages")?;
    let renderer = match request.get("renderer").and_then(Value::as_str) {
        Some(word) => Some(DocumentRenderer::parse(word).ok_or_else(|| {
            format!("{PLUGIN_NAME} renderImages renderer must be libreoffice or poppler")
        })?),
        None => None,
    };
    let pages = match request.get("pages") {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => {
            let mut pages = Vec::with_capacity(items.len());
            for item in items {
                let Some(page) = item.as_u64() else {
                    return Err(format!(
                        "{PLUGIN_NAME} renderImages pages entries must be non-negative integers"
                    ));
                };
                pages.push(page);
            }
            Some(pages)
        }
        Some(_) => {
            return Err(format!("{PLUGIN_NAME} renderImages pages must be an array"));
        }
    };
    let dpi = match request.get("dpi") {
        None | Some(Value::Null) => None,
        Some(value) => Some(
            value
                .as_u64()
                .and_then(|dpi| u32::try_from(dpi).ok())
                .ok_or_else(|| format!("{PLUGIN_NAME} renderImages dpi must be a u32"))?,
        ),
    };
    Ok(
        match state.kit.render_images(RenderImagesRequest {
            extension,
            source,
            renderer,
            pages,
            sheet: optional_string(&request, "sheet"),
            range: optional_string(&request, "range"),
            dpi,
            max_images: require_u64(&request, "maxImages", "renderImages")?,
            max_pixels: require_u64(&request, "maxPixels", "renderImages")?,
            max_dimension: require_u64(&request, "maxDimension", "renderImages")?,
            max_bytes: require_u64(&request, "maxBytes", "renderImages")?,
        }) {
            Ok(result) => json!({
                "images": result.images.iter().map(crate::types::image_to_wire).collect::<Vec<_>>(),
                "pageCount": result.page_count,
                "dpi": result.dpi,
                "missingFonts": result.missing_fonts,
                "renderer": result.renderer.word(),
            }),
            Err(error) => error.envelope(),
        },
    )
}

fn convert_to_reply(state: &ShellState, payload: &[u8]) -> Result<Value, String> {
    let request = decode(payload, "convertTo")?;
    let output = output_from(&request, "convertTo")?;
    Ok(
        match state.kit.convert_to(ConversionRequest {
            extension: require_str(&request, "extension", "convertTo")?.to_owned(),
            format: require_str(&request, "format", "convertTo")?.to_owned(),
            sheet: optional_string(&request, "sheet"),
            source: source_from(&request, "convertTo")?,
            output,
        }) {
            Ok(result) => file_reply(&result),
            Err(error) => error.envelope(),
        },
    )
}

fn recalculate_reply(state: &ShellState, payload: &[u8]) -> Result<Value, String> {
    let request = decode(payload, "recalculate")?;
    let output = output_from(&request, "recalculate")?;
    Ok(
        match state.kit.recalculate(RecalculationRequest {
            extension: require_str(&request, "extension", "recalculate")?.to_owned(),
            format: require_str(&request, "format", "recalculate")?.to_owned(),
            source: source_from(&request, "recalculate")?,
            output,
        }) {
            Ok(result) => file_reply(&result),
            Err(error) => error.envelope(),
        },
    )
}

/// Serves one service method and wraps classified failures as the body
/// error envelope.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
    let reply = match method {
        office_kit::METHOD_DESCRIBE => json!({
            "plugin": PLUGIN_NAME,
            "service": office_kit::SERVICE_NAME,
            "abiVersion": ABI_VERSION,
            "outputDirectory": state.kit.output_directory(),
        }),
        office_kit::METHOD_CONVERT => convert_reply(state, payload)?,
        office_kit::METHOD_RENDER_IMAGES => render_images_reply(state, payload)?,
        office_kit::METHOD_CONVERT_TO => convert_to_reply(state, payload)?,
        office_kit::METHOD_RECALCULATE => recalculate_reply(state, payload)?,
        office_kit::METHOD_DISCOVER_RUNTIME => {
            json!({ "runtime": state.kit.discover_runtime() })
        }
        office_kit::METHOD_OPEN_DOCUMENT => match state.kit.open_document() {
            Ok(document) => document,
            Err(error) => error.envelope(),
        },
        office_kit::METHOD_RENDER => {
            let request = decode(payload, "render")?;
            let path = require_str(&request, "path", "render")?;
            let priority = priority_from(&request, "render")?;
            let version = request.get("version").and_then(Value::as_str);
            let bytes = request.get("bytes").and_then(Value::as_u64);
            match state.kit.render_preview(path, priority, version, bytes) {
                Ok(result) => result,
                Err(error) => error.envelope(),
            }
        }
        office_kit::METHOD_GENERATION => {
            json!({ "generation": state.kit.generation() })
        }
        office_kit::METHOD_OUTPUT_DIRECTORY => {
            json!({ "outputDirectory": state.kit.output_directory() })
        }
        other => return Err(format!("unknown {PLUGIN_NAME} method {other}")),
    };
    serde_json::to_vec(&reply).map_err(|error| format!("reply encode: {error}"))
}

fn file_reply(result: &crate::types::OfficeFileResult) -> Value {
    let mut value = json!({
        "path": result.path,
        "bytes": result.bytes,
        "missingFonts": result.missing_fonts,
    });
    if let Some(page_count) = result.page_count
        && let Some(object) = value.as_object_mut()
    {
        object.insert("pageCount".to_owned(), json!(page_count));
    }
    value
}

pub unsafe extern "C" fn call(
    handle: *mut c_void,
    method: u32,
    payload: *const u8,
    payload_len: usize,
    out: *mut u8,
    out_cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    let payload: &[u8] = if payload.is_null() || payload_len == 0 {
        &[]
    } else {
        // SAFETY: the host delivers `payload_len` readable bytes.
        unsafe { fr_host_link::read_host_slice(payload, payload_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until teardown.
    let state = unsafe { &*handle.cast::<ShellState>() };
    let reply = match dispatch(state, method, payload) {
        Ok(reply) => reply,
        Err(error) => {
            let body = WireError::office(&OfficeKitError::new(
                crate::error::OfficeKitErrorCode::Failed,
                error,
            ))
            .envelope()
            .to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, out_cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, out_cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub unsafe extern "C" fn teardown(handle: *mut c_void) {
    if handle.is_null() {
        return;
    }
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.kit.dispose();
}

pub unsafe extern "C" fn on_event(
    handle: *mut c_void,
    event: u32,
    _mode: u32,
    in_data: *const u8,
    in_len: usize,
    _next_available: u32,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() || event != EV_SESSION_DISPOSED {
        return STATUS_FAILED;
    }
    let payload: &[u8] = if in_data.is_null() || in_len == 0 {
        &[]
    } else {
        // SAFETY: the host delivers `in_len` readable bytes.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    let Ok(value) = serde_json::from_slice::<Value>(payload) else {
        return STATUS_FAILED;
    };
    let Some(session) = value.get("sessionId").and_then(Value::as_str) else {
        return STATUS_FAILED;
    };
    // SAFETY: the handle was produced by `setup` and is valid until teardown.
    let state = unsafe { &*handle.cast::<ShellState>() };
    state.kit.release_owner(session);
    // Emit chains hand each listener's return to the next: echo the payload.
    // SAFETY: host buffer contract.
    if unsafe { write_out(payload, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

pub const unsafe extern "C" fn on_next(
    _handle: *mut c_void,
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
