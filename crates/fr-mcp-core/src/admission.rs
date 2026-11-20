// Rust guideline compliant 2026-11-07
//! The image admission pipeline (dsh `tools.ts:307-446` 1:1): decode
//! preflight, model-route gate, the `SAVE_IMAGE` save loop, and the
//! ordered content projection.
//!
//! The pipeline runs inside `execute_tool` (the durable SAVE side
//! effects happen exactly once per execution); the staged projection
//! blocks ride a per-token cache the `projectContent` route serves, the
//! dsh `projections` `WeakMap` twin.

use serde_json::{Value, json};

/// The durable image vocabulary (dsh `IMAGE_MEDIA_TYPES`).
pub const IMAGE_MEDIA_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];

/// One preflighted image ready for the save loop (the dsh
/// `SaveImageAttachment` twin: canonical base64 text plus the wire
/// media type).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DecodedImage {
    /// The content-array index this image block occupied, so the save
    /// loop keys its durable reference by the block's own position
    /// instead of relying on a parallel index vector staying aligned.
    pub index: usize,
    /// The canonical base64 payload (verbatim from the wire block).
    pub data: String,
    /// The declared durable media type.
    pub media_type: String,
}

/// The decode refusal reasons (dsh `decodeImage` verbatim).
const BAD_MEDIA_TYPE: &str = "the declared media type is not PNG, JPEG, WebP, or GIF";
const BAD_BASE64: &str = "the image data is not canonical base64";

/// Whether one untrusted content array declares at least one image
/// block (dsh `containsImage`).
#[must_use]
pub fn contains_image(content: &[Value]) -> bool {
    content.iter().any(|value| {
        value
            .as_object()
            .and_then(|object| object.get("type"))
            .and_then(Value::as_str)
            == Some("image")
    })
}

/// Decodes one image block without accepting base64 aliases (dsh
/// `decodeImage`).
///
/// The declared MIME must be in the durable vocabulary and the payload
/// must be canonical base64 by regex shape plus a decode/re-encode
/// round trip. `index` is the block's position in the content array,
/// carried so the save loop never depends on a parallel index vector.
///
/// # Errors
///
/// The verbatim refusal reason.
pub fn decode_image(block: &Value, index: usize) -> Result<DecodedImage, &'static str> {
    let media_type = block
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !IMAGE_MEDIA_TYPES.contains(&media_type) {
        return Err(BAD_MEDIA_TYPE);
    }
    let data = block
        .get("data")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if !is_canonical_base64(data) {
        return Err(BAD_BASE64);
    }
    let bytes = fr_wire::base64::decode_base64(data).map_err(|_error| BAD_BASE64)?;
    if fr_wire::base64::encode_base64(&bytes) != data {
        return Err(BAD_BASE64);
    }
    Ok(DecodedImage {
        index,
        data: data.to_owned(),
        media_type: media_type.to_owned(),
    })
}

/// The canonical-base64 shape (dsh `CANONICAL_BASE64`): full
/// four-character groups, one optional `==`/`=` tail group.
fn is_canonical_base64(text: &str) -> bool {
    let bytes = text.as_bytes();
    let mut index = 0;
    while bytes.len().saturating_sub(index) > 4 {
        if !bytes[index..index + 4].iter().all(|byte| is_b64(*byte)) {
            return false;
        }
        index += 4;
    }
    let tail = &bytes[index..];
    let first_pad = tail.iter().position(|&byte| byte == b'=');
    let (body, padding) =
        first_pad.map_or_else(|| (tail, &tail[..0]), |at| (&tail[..at], &tail[at..]));
    padding.len() <= 2
        && tail.len() <= 4
        && body.iter().all(|byte| is_b64(*byte))
        && padding.iter().all(|&byte| byte == b'=')
}

/// One base64 alphabet member.
const fn is_b64(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'+' || byte == b'/'
}

/// The stable refusal text for one image block (dsh `imageDiagnostic`).
#[must_use]
pub fn image_diagnostic(block: &Value, reason: &str) -> String {
    let media_type = block
        .get("mimeType")
        .and_then(Value::as_str)
        .unwrap_or("unknown media type");
    format!(
        "[image unavailable: {media_type}; {reason}; raw image data remains available to programmatic callers]"
    )
}

/// Projects ordered MCP blocks into the core content vocabulary (dsh
/// `projectContent`).
///
/// Text-like runs newline-coalesce, the image projector's block splits
/// a run at its original position, and an empty projection falls back
/// to the no-content notice.
#[must_use]
pub fn project_content(
    content: &[Value],
    tool_name: &str,
    image: impl Fn(&Value, usize) -> Value,
) -> Vec<Value> {
    let mut projected: Vec<Value> = Vec::new();
    let mut run: Vec<String> = Vec::new();
    let flush_run = |run: &mut Vec<String>, projected: &mut Vec<Value>| {
        if run.is_empty() {
            return;
        }
        let joined = run.join("\n");
        run.clear();
        projected.push(json!({ "type": "text", "text": joined }));
    };
    for (index, value) in content.iter().enumerate() {
        let Some(object) = value.as_object() else {
            run.push("[unsupported MCP content block: expected an object]".to_owned());
            continue;
        };
        match object
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default()
        {
            "text" => {
                if let Some(block_text) = object.get("text").and_then(Value::as_str) {
                    run.push(block_text.to_owned());
                }
            }
            "image" => {
                flush_run(&mut run, &mut projected);
                projected.push(image(value, index));
            }
            "resource_link" => {
                let name = object.get("name").and_then(Value::as_str);
                let uri = object.get("uri").and_then(Value::as_str);
                match (name, uri) {
                    (Some(name), Some(uri)) => {
                        run.push(format!("Resource link: {name} ({uri})"));
                    }
                    _ => run.push(
                        "[resource link unavailable: the MCP block is missing its name or URI]"
                            .to_owned(),
                    ),
                }
            }
            "audio" => {
                let media_type = object
                    .get("mimeType")
                    .and_then(Value::as_str)
                    .unwrap_or("unknown media type");
                run.push(format!(
                    "[audio result unsupported: {media_type}; raw audio data remains available to programmatic callers]"
                ));
            }
            "resource" => {
                run.push(
                    "[embedded resource unsupported; raw resource data remains available to programmatic callers]"
                        .to_owned(),
                );
            }
            other => run.push(format!("[unsupported MCP content type: {other}]")),
        }
    }
    flush_run(&mut run, &mut projected);
    if projected.is_empty() {
        return vec![
            json!({ "type": "text", "text": format!("({tool_name} returned no model-visible content)") }),
        ];
    }
    projected
}

/// Whether one save-loop refusal code is caller-correctable (the dsh
/// `isImageAdmissionError` code-set membership).
#[must_use]
pub fn is_admission_code(code: &str) -> bool {
    ADMISSION_CODES.contains(&code)
}

/// The admission code family (the dsh `IMAGE_ADMISSION_ERROR_CODES`
/// table order).
const ADMISSION_CODES: [&str; 9] = [
    "TOO_MANY_IMAGES",
    "IMAGES_TOO_LARGE",
    "UNSUPPORTED_IMAGE_TYPE",
    "INVALID_IMAGE_BASE64",
    "INVALID_IMAGE",
    "IMAGE_TYPE_MISMATCH",
    "IMAGE_TOO_LARGE",
    "IMAGE_TOO_MANY_PIXELS",
    "IMAGE_DIMENSION_TOO_LARGE",
];

#[cfg(test)]
mod tests;
