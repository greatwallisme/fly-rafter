// Rust guideline compliant 2026-12-30
//! The three Office tool bodies (dsh `tool-document/src/index.ts` execute
//! functions 1:1).

use serde_json::{Value, json};

use crate::config::Config;
use crate::error::{BodyError, office_kit_failure_code};
use crate::formats::{
    OfficeConvertArgs, OfficeOperationName, OfficeRecalculateArgs, OfficeRenderArgs,
    OfficeToolName, check_conversion_arguments, check_parameter_names, check_render_arguments,
    extension_of, input_family,
};
use crate::seams::{
    AttachmentLimits, Backend, FsFailure, ImageRef, OfficeFailure, Route, SaveImage,
};

/// The source descriptor the Office provider reads.
#[derive(Debug, Clone)]
struct Prepared {
    source: Value,
    display_path: String,
    path: String,
}

fn plain(message: impl Into<String>) -> BodyError {
    BodyError {
        name: "Error".to_owned(),
        code: None,
        message: message.into(),
    }
}

fn invalid_provider_output(operation: &str, display_path: &str, field: &str) -> BodyError {
    BodyError::office(
        "OFFICE_INVALID_OUTPUT",
        format!(
            "cannot {operation} \"{display_path}\": the Office provider returned an invalid result (missing or invalid {field})"
        ),
    )
}

struct RenderFields {
    images: Vec<Value>,
    page_count: Value,
    dpi: Value,
    missing_fonts: Value,
    renderer: Value,
}

fn render_fields(result: &Value, display_path: &str) -> Result<RenderFields, BodyError> {
    let images = result
        .get("images")
        .and_then(Value::as_array)
        .cloned()
        .ok_or_else(|| invalid_provider_output("render", display_path, "images"))?;
    let page_count = result
        .get("pageCount")
        .filter(|value| value.is_u64())
        .cloned()
        .ok_or_else(|| invalid_provider_output("render", display_path, "pageCount"))?;
    let dpi = result
        .get("dpi")
        .filter(|value| value.is_u64())
        .cloned()
        .ok_or_else(|| invalid_provider_output("render", display_path, "dpi"))?;
    let missing_fonts = result
        .get("missingFonts")
        .filter(|value| value.is_array())
        .cloned()
        .ok_or_else(|| invalid_provider_output("render", display_path, "missingFonts"))?;
    let renderer = result
        .get("renderer")
        .filter(|value| matches!(value.as_str(), Some("libreoffice" | "poppler")))
        .cloned()
        .ok_or_else(|| invalid_provider_output("render", display_path, "renderer"))?;
    Ok(RenderFields {
        images,
        page_count,
        dpi,
        missing_fonts,
        renderer,
    })
}

fn required_string<'a>(args: &'a Value, field: &str) -> Result<&'a str, BodyError> {
    args.get(field)
        .and_then(Value::as_str)
        .ok_or_else(|| BodyError::tool_args(&[format!("{field} must be a string")]))
}

fn optional_string(args: &Value, field: &str) -> Result<Option<String>, BodyError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(value)) => Ok(Some(value.clone())),
        Some(_) => Err(BodyError::tool_args(&[format!("{field} must be a string")])),
    }
}

fn optional_integer(args: &Value, field: &str) -> Result<Option<i64>, BodyError> {
    match args.get(field) {
        None | Some(Value::Null) => Ok(None),
        Some(Value::Number(number)) => number
            .as_i64()
            .map(Some)
            .ok_or_else(|| BodyError::tool_args(&[format!("{field} must be an integer")])),
        Some(_) => Err(BodyError::tool_args(&[format!(
            "{field} must be an integer"
        )])),
    }
}

fn parse_render_args(args: &Value) -> Result<OfficeRenderArgs, BodyError> {
    let input = required_string(args, "input")?.to_owned();
    let pages = match args.get("pages") {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => {
            let mut pages = Vec::with_capacity(items.len());
            for item in items {
                let Some(page) = item.as_i64() else {
                    return Err(BodyError::tool_args(&[
                        "pages must list distinct one-based page numbers".to_owned(),
                    ]));
                };
                if page < 1 {
                    return Err(BodyError::tool_args(&[
                        "pages must list distinct one-based page numbers".to_owned(),
                    ]));
                }
                pages.push(u64::try_from(page).unwrap_or(0));
            }
            Some(pages)
        }
        Some(_) => {
            return Err(BodyError::tool_args(&[
                "pages must list distinct one-based page numbers".to_owned(),
            ]));
        }
    };
    Ok(OfficeRenderArgs {
        input,
        pages,
        sheet: optional_string(args, "sheet")?,
        range: optional_string(args, "range")?,
        dpi: optional_integer(args, "dpi")?,
        renderer: optional_string(args, "renderer")?,
    })
}

fn parse_convert_args(args: &Value) -> Result<OfficeConvertArgs, BodyError> {
    Ok(OfficeConvertArgs {
        input: required_string(args, "input")?.to_owned(),
        format: required_string(args, "format")?.to_owned(),
        sheet: optional_string(args, "sheet")?,
    })
}

fn parse_recalculate_args(args: &Value) -> Result<OfficeRecalculateArgs, BodyError> {
    Ok(OfficeRecalculateArgs {
        input: required_string(args, "input")?.to_owned(),
        format: required_string(args, "format")?.to_owned(),
    })
}

/// The model-facing failure for one classified Office provider error (dsh
/// `officeFailure`).
fn office_failure(
    verb: &str,
    path: &str,
    failure: &OfficeFailure,
    renderer: Option<&str>,
) -> BodyError {
    if failure.name == "FsError" {
        return BodyError::fs(&failure.code, failure.message.clone());
    }
    if failure.name != "OfficeKitError" {
        return BodyError::coded(&failure.name, &failure.code, failure.message.clone());
    }
    let code = office_kit_failure_code(&failure.code);
    let hint = if failure.code == "unavailable" {
        if renderer == Some("poppler") {
            " Omit renderer, or choose libreoffice."
        } else {
            " Tell the user this operation is unavailable, or retry later if the cause may be temporary; do not substitute system soffice, npx, or another converter."
        }
    } else if failure.code == "busy" {
        " Retry after other document operations finish."
    } else if failure.code == "output-too-large" && verb == "render" {
        " Select fewer pages, a smaller range, or a lower dpi."
    } else {
        ""
    };
    BodyError::office(
        code,
        format!("cannot {verb} \"{path}\": {}{hint}", failure.message),
    )
}

fn fs_failure(path: &str, failure: &FsFailure, not_found: bool) -> BodyError {
    if not_found {
        return BodyError::fs("FS_NOT_FOUND", format!("cannot read \"{path}\": not found"));
    }
    BodyError::fs(&failure.code, failure.message.clone())
}

/// Resolves the input through the filesystem backend, authorizes one byte of
/// content read, and builds the deferred source descriptor (dsh
/// `prepareInput`).
fn prepare_input(
    backend: &dyn Backend,
    operation: OfficeOperationName,
    input: &str,
    agent: Option<&str>,
) -> Result<Prepared, BodyError> {
    let Some(agent) = agent else {
        return Err(BodyError::context_unavailable(format!(
            "cannot {} \"{input}\": Office tools run only in an Agent step",
            operation.verb()
        )));
    };
    let cwd = backend.working_directory_ensure(agent).map_err(plain)?;
    let target = backend
        .fs_resolve(input, &cwd)
        .map_err(|failure| BodyError::fs(&failure.code, failure.message))?;
    let info = backend
        .fs_stat(&target)
        .map_err(|failure| BodyError::fs(&failure.code, failure.message))?
        .ok_or_else(|| {
            fs_failure(
                &target.display_path,
                &FsFailure {
                    code: "FS_NOT_FOUND".to_owned(),
                    message: String::new(),
                },
                true,
            )
        })?;
    if info.kind != "file" {
        return Err(BodyError::fs(
            "FS_NOT_REGULAR_FILE",
            format!(
                "cannot read \"{}\": not a regular file",
                target.display_path
            ),
        ));
    }
    // authorizeContent: read one byte, then refuse a source changed since
    // the authorizing stat.
    backend
        .fs_read_byte_range(&target, 0, 1)
        .map_err(|failure| BodyError::fs(&failure.code, failure.message))?;
    let assert_unchanged = |backend: &dyn Backend| -> Result<(), BodyError> {
        let current = backend
            .fs_stat(&target)
            .map_err(|failure| BodyError::fs(&failure.code, failure.message))?;
        match current {
            Some(current) if current.kind == "file" && current.version == info.version => Ok(()),
            _ => Err(office_failure(
                operation.verb(),
                &target.display_path,
                &OfficeFailure {
                    name: "OfficeKitError".to_owned(),
                    code: "source-changed".to_owned(),
                    message: "The source changed.".to_owned(),
                },
                None,
            )),
        }
    };
    assert_unchanged(backend)?;
    let path = target.target_key.clone();
    let key = serde_json::to_string(&[agent, path.as_str()])
        .map_err(|error| plain(format!("office source key encode failed: {error}")))?;
    let mut source = json!({
        "key": key,
        "version": info.version,
        "path": path,
    });
    if let Some(size) = info.size
        && let Some(object) = source.as_object_mut()
    {
        object.insert("bytes".to_owned(), json!(size));
    }
    Ok(Prepared {
        display_path: target.display_path.clone(),
        source,
        path,
    })
}

/// The calling step's frame: arguments, agent, and model route.
struct Frame<'a> {
    args: &'a Value,
    agent: Option<&'a str>,
    route: Option<Route>,
}

fn parse_frame(frame: &Value) -> Result<Frame<'_>, BodyError> {
    let call = frame
        .get("call")
        .ok_or_else(|| plain("tool execute frame requires call"))?;
    let args = call.get("arguments").unwrap_or(&Value::Null);
    let agent = call.get("agent").and_then(Value::as_str);
    let route = call
        .get("route")
        .filter(|value| !value.is_null())
        .and_then(|route| {
            let provider = route.get("provider")?.as_str()?;
            let model = route.get("model")?.as_str()?;
            Some(Route {
                provider: provider.to_owned(),
                model: model.to_owned(),
            })
        });
    Ok(Frame { args, agent, route })
}

fn resolve_route(backend: &dyn Backend, frame: &Frame<'_>) -> Result<Option<Route>, BodyError> {
    if let Some(route) = &frame.route {
        return Ok(Some(route.clone()));
    }
    let Some(agent) = frame.agent else {
        return Ok(None);
    };
    backend.request_header_route(agent).map_err(plain)
}

fn assert_render_route(
    backend: &dyn Backend,
    frame: &Frame<'_>,
    display_path: &str,
) -> Result<(), BodyError> {
    let route = resolve_route(backend, frame)?;
    let Some(route) = route else {
        return Err(BodyError::context_unavailable(format!(
            "cannot render \"{display_path}\": the current model route could not be resolved"
        )));
    };
    let modalities = backend
        .llm_input_modalities(&route.provider, &route.model)
        .map_err(plain)?;
    if !modalities.iter().any(|modality| modality == "image") {
        return Err(BodyError::office(
            "MODEL_DOES_NOT_SUPPORT_IMAGES",
            format!(
                "cannot render \"{display_path}\": model \"{}\" does not accept images",
                route.model
            ),
        ));
    }
    Ok(())
}

fn basename(path: &str) -> &str {
    path.rsplit(['/', '\\']).next().unwrap_or(path)
}

fn stem(path: &str) -> &str {
    let name = basename(path);
    match name.rfind('.') {
        Some(dot) if dot > 0 => &name[..dot],
        _ => name,
    }
}

fn render_payload(
    args: &OfficeRenderArgs,
    prepared: &Prepared,
    config: &Config,
    limits: &AttachmentLimits,
) -> Value {
    let extension = extension_of(&args.input);
    let mut payload = json!({
        "extension": extension,
        "source": prepared.source,
        "maxImages": config.max_images.min(limits.images_per_message),
        "maxPixels": config.max_image_pixels.min(limits.image_pixels),
        "maxDimension": config.max_image_dimension.min(limits.image_dimension),
        "maxBytes": config.max_image_bytes.min(limits.message_image_bytes),
    });
    if let Some(object) = payload.as_object_mut() {
        if let Some(pages) = &args.pages {
            object.insert("pages".to_owned(), json!(pages));
        }
        if let Some(sheet) = &args.sheet {
            object.insert("sheet".to_owned(), json!(sheet));
        }
        if let Some(range) = &args.range {
            object.insert("range".to_owned(), json!(range));
        }
        if let Some(dpi) = args.dpi {
            object.insert("dpi".to_owned(), json!(dpi));
        }
        if let Some(renderer) = &args.renderer {
            object.insert("renderer".to_owned(), json!(renderer));
        }
    }
    payload
}

fn decode_render_pngs(
    raw_images: &[Value],
    limit: u64,
    display_path: &str,
) -> Result<Vec<Vec<u8>>, BodyError> {
    let mut pngs: Vec<Vec<u8>> = Vec::with_capacity(raw_images.len());
    for image in raw_images {
        let encoded = image.get("png").and_then(Value::as_str).unwrap_or_default();
        let png = fr_wire::base64::decode_base64(encoded).map_err(|error| {
            plain(format!(
                "cannot render \"{display_path}\": the provider returned invalid image data: {error:?}"
            ))
        })?;
        if u64::try_from(png.len()).unwrap_or(u64::MAX) > limit {
            return Err(BodyError::office(
                "OFFICE_OUTPUT_TOO_LARGE",
                format!(
                    "cannot render \"{display_path}\": an image exceeds the {limit}-byte image limit; select a smaller range or a lower dpi"
                ),
            ));
        }
        pngs.push(png);
    }
    Ok(pngs)
}

fn render_entries(
    raw_images: &[Value],
    refs: &[ImageRef],
    display_path: &str,
) -> Result<Vec<Value>, BodyError> {
    let mut images = Vec::with_capacity(raw_images.len());
    for (index, image) in raw_images.iter().enumerate() {
        let reference = refs.get(index).ok_or_else(|| {
            plain(format!(
                "cannot render \"{display_path}\": the attachment service returned too few references"
            ))
        })?;
        if reference.media_type == "image/gif" {
            return Err(plain(format!(
                "cannot render \"{display_path}\": the attachment service stored a rendered PNG as GIF"
            )));
        }
        let mut entry = json!({
            "attachmentId": reference.attachment_id,
            "mediaType": reference.media_type,
            "bytes": reference.bytes,
            "width": reference.width,
            "height": reference.height,
        });
        if let Some(object) = entry.as_object_mut() {
            if let Some(page) = image.get("page") {
                object.insert("page".to_owned(), page.clone());
            }
            if let Some(sheet) = image.get("sheet") {
                object.insert("sheet".to_owned(), sheet.clone());
            }
            if let Some(range) = image.get("range") {
                object.insert("range".to_owned(), range.clone());
            }
            if let Some((width, height)) = reference.original_dimensions {
                object.insert(
                    "originalDimensions".to_owned(),
                    json!({ "width": width, "height": height }),
                );
            }
        }
        images.push(entry);
    }
    Ok(images)
}

/// The `document_render` body.
///
/// # Errors
///
/// Every refusal family the dsh tool throws.
pub fn execute_render(
    backend: &dyn Backend,
    config: &Config,
    frame: &Value,
) -> Result<Value, BodyError> {
    let frame = parse_frame(frame)?;
    check_parameter_names(OfficeToolName::Render, frame.args)?;
    let args = parse_render_args(frame.args)?;
    let family = input_family(OfficeOperationName::Render, &args.input)?;
    check_render_arguments(&args, family)?;
    let prepared = prepare_input(
        backend,
        OfficeOperationName::Render,
        &args.input,
        frame.agent,
    )?;
    let limits = backend.attachment_limits().map_err(plain)?;
    assert_render_route(backend, &frame, &prepared.display_path)?;
    let payload = render_payload(&args, &prepared, config, &limits);
    let result = backend
        .office_call(
            fr_wire::services::office_kit::METHOD_RENDER_IMAGES,
            &payload,
        )
        .map_err(|failure| {
            office_failure(
                "render",
                &prepared.display_path,
                &failure,
                args.renderer.as_deref(),
            )
        })?;
    let fields = render_fields(&result, &prepared.display_path)?;
    let raw_images = fields.images;
    let pngs = decode_render_pngs(&raw_images, limits.image_bytes, &prepared.display_path)?;
    let stem_name = basename(&prepared.display_path);
    let save: Vec<SaveImage> = pngs
        .iter()
        .enumerate()
        .map(|(index, png)| SaveImage {
            data: png.clone(),
            media_type: "image/png".to_owned(),
            name: format!("{stem_name}-{}.png", index + 1),
        })
        .collect();
    let refs = backend.save_images(&save).map_err(|failure| {
        BodyError::attachment(
            &failure.code,
            format!(
                "cannot render \"{}\": {}",
                prepared.display_path, failure.message
            ),
        )
    })?;
    let images = render_entries(&raw_images, &refs, &prepared.display_path)?;
    Ok(json!({
        "operation": "render",
        "path": prepared.path,
        "pageCount": fields.page_count,
        "dpi": fields.dpi,
        "images": images,
        "missingFonts": fields.missing_fonts,
        "renderer": fields.renderer,
    }))
}

/// The output-store owner: the root Session of the caller's subagent tree,
/// or the calling Session when the tree root is disposed.
fn output_owner(backend: &dyn Backend, agent: &str) -> Result<String, BodyError> {
    match backend.subagents_root_of(agent) {
        Ok(root) => Ok(root),
        Err(failure) if failure.code == "UNAUTHORIZED" => Ok(agent.to_owned()),
        Err(failure) => Err(BodyError::coded(
            "SubagentError",
            &failure.code,
            failure.message,
        )),
    }
}

struct FileFields {
    host_file: String,
    bytes: Value,
    missing_fonts: Value,
    page_count: Option<Value>,
}

fn file_fields(
    result: &Value,
    operation: &str,
    display_path: &str,
) -> Result<FileFields, BodyError> {
    let host_file = result
        .get("path")
        .and_then(Value::as_str)
        .ok_or_else(|| invalid_provider_output(operation, display_path, "path"))?
        .to_owned();
    let bytes = result
        .get("bytes")
        .filter(|value| value.is_u64())
        .cloned()
        .ok_or_else(|| invalid_provider_output(operation, display_path, "bytes"))?;
    let missing_fonts = result
        .get("missingFonts")
        .filter(|value| value.is_array())
        .cloned()
        .ok_or_else(|| invalid_provider_output(operation, display_path, "missingFonts"))?;
    let page_count = match result.get("pageCount").filter(|value| !value.is_null()) {
        Some(value) if value.is_u64() => Some(value.clone()),
        Some(_) => {
            return Err(invalid_provider_output(
                operation,
                display_path,
                "pageCount",
            ));
        }
        None => None,
    };
    Ok(FileFields {
        host_file,
        bytes,
        missing_fonts,
        page_count,
    })
}

/// The shared file-producing body (`document_convert` / `document_recalculate`).
fn execute_file(
    backend: &dyn Backend,
    frame: &Value,
    operation: OfficeOperationName,
    input: &str,
    format: &str,
    sheet: Option<&str>,
) -> Result<Value, BodyError> {
    let prepared = prepare_input(
        backend,
        operation,
        input,
        frame
            .get("call")
            .and_then(|call| call.get("agent"))
            .and_then(Value::as_str),
    )?;
    let agent = frame
        .pointer("/call/agent")
        .and_then(Value::as_str)
        .unwrap_or_default();
    // The converted file must be readable in the execution world.
    let directory_reply = backend
        .office_call(
            fr_wire::services::office_kit::METHOD_OUTPUT_DIRECTORY,
            &json!({}),
        )
        .map_err(|failure| {
            office_failure(operation.verb(), &prepared.display_path, &failure, None)
        })?;
    let output_directory = directory_reply
        .get("outputDirectory")
        .and_then(Value::as_str)
        .filter(|value| !value.is_empty())
        .ok_or_else(|| {
            invalid_provider_output(operation.verb(), &prepared.display_path, "outputDirectory")
        })?;
    if backend
        .fs_process_path_from_host_path(output_directory)
        .is_none()
    {
        return Err(BodyError::office(
            "OFFICE_UNSUPPORTED_REMOTE_WORKSPACE",
            format!(
                "cannot {} \"{}\": converted files are not available when the workspace is on a remote host",
                operation.verb(),
                prepared.display_path
            ),
        ));
    }
    let owner = output_owner(backend, agent)?;
    let output = json!({
        "owner": owner,
        "name": format!("{}.{format}", stem(&prepared.display_path)),
    });
    let extension = extension_of(input);
    let (method, payload) = if operation == OfficeOperationName::Convert {
        let mut payload = json!({
            "extension": extension,
            "format": format,
            "source": prepared.source,
            "output": output,
        });
        if let Some(sheet) = sheet
            && let Some(object) = payload.as_object_mut()
        {
            object.insert("sheet".to_owned(), json!(sheet));
        }
        (fr_wire::services::office_kit::METHOD_CONVERT_TO, payload)
    } else {
        (
            fr_wire::services::office_kit::METHOD_RECALCULATE,
            json!({
                "extension": extension,
                "format": format,
                "source": prepared.source,
                "output": output,
            }),
        )
    };
    let result = backend.office_call(method, &payload).map_err(|failure| {
        office_failure(operation.verb(), &prepared.display_path, &failure, None)
    })?;
    let fields = file_fields(&result, operation.verb(), &prepared.display_path)?;
    let file = backend
        .fs_process_path_from_host_path(&fields.host_file)
        .ok_or_else(|| plain("the converted file path is not readable in this workspace"))?;
    let mut value = json!({
        "operation": operation.verb(),
        "path": prepared.path,
        "file": file,
        "format": format,
        "bytes": fields.bytes,
        "missingFonts": fields.missing_fonts,
    });
    if let Some(page_count) = fields.page_count
        && let Some(object) = value.as_object_mut()
    {
        object.insert("pageCount".to_owned(), page_count);
    }
    Ok(value)
}

/// The `document_convert` body.
///
/// # Errors
///
/// Every refusal family the dsh tool throws.
pub fn execute_convert(backend: &dyn Backend, frame: &Value) -> Result<Value, BodyError> {
    let parsed = parse_frame(frame)?;
    check_parameter_names(OfficeToolName::Convert, parsed.args)?;
    let args = parse_convert_args(parsed.args)?;
    let family = input_family(OfficeOperationName::Convert, &args.input)?;
    check_conversion_arguments(&args, family)?;
    execute_file(
        backend,
        frame,
        OfficeOperationName::Convert,
        &args.input,
        &args.format,
        args.sheet.as_deref(),
    )
}

/// The `document_recalculate` body.
///
/// # Errors
///
/// Every refusal family the dsh tool throws.
pub fn execute_recalculate(backend: &dyn Backend, frame: &Value) -> Result<Value, BodyError> {
    let parsed = parse_frame(frame)?;
    check_parameter_names(OfficeToolName::Recalculate, parsed.args)?;
    let args = parse_recalculate_args(parsed.args)?;
    input_family(OfficeOperationName::Recalculate, &args.input)?;
    execute_file(
        backend,
        frame,
        OfficeOperationName::Recalculate,
        &args.input,
        &args.format,
        None,
    )
}

/// The render output endpoint body.
#[must_use]
pub fn render_images_content(value: &Value) -> Vec<Value> {
    crate::content::render_images_content(value)
}

/// The convert/recalculate output endpoint body.
#[must_use]
pub fn render_file_content(value: &Value) -> Vec<Value> {
    crate::content::render_file_content(value)
}

/// The `presentCall` payload for one tool call.
#[must_use]
pub fn present_call(tool: OfficeToolName, args: &Value) -> Value {
    let input = args
        .get("input")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let (title, kind) = match tool {
        OfficeToolName::Render => (format!("Render {input}"), "read"),
        OfficeToolName::Convert => {
            let format = args
                .get("format")
                .and_then(Value::as_str)
                .unwrap_or_default();
            (format!("Convert {input} to {format}"), "other")
        }
        OfficeToolName::Recalculate => (format!("Recalculate {input}"), "other"),
    };
    json!({
        "card": "generic",
        "title": title,
        "kind": kind,
        "locations": [{ "path": input }],
    })
}
