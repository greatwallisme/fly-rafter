//! ACP prompt-content admission and assistant projection (dsh
//! `acp/src/content.ts` behavior).
//!
//! Admission validates every wire block before the image batch is
//! published, then rebuilds the ordered durable content: text runs merge,
//! resource links render their baseline textual form, and images carry
//! the durable attachment references. Assistant output re-reads images
//! from the attachment store and delivers them as inline base64.

use fr_wire::acp::AcpContentBlock;
use fr_wire::content::{ContentBlock, KnownContentBlock};
use fr_wire::services::attachments;
use serde_json::{Value, json};

use crate::error::AcpError;
use crate::link::Link;
use crate::model_control::{Selection, model_info};

/// The raster formats shared by ACP image blocks and the attachment
/// vocabulary.
pub const IMAGE_MEDIA_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];

/// The attachment admission codes a caller can correct by fixing the
/// proposed image content (the fr-attachment `IMAGE_ADMISSION_CODES`
/// mirror; the plugin rlib is not linked, so the frozen list lives
/// here).
const IMAGE_ADMISSION_CODES: [&str; 9] = [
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

/// Whether this bridge may truthfully advertise inline image prompts.
///
/// The deployment attachment store must accept a raster media type, the
/// deployment route must be declared, and that exact model must declare
/// image input. Unknown service, route, or capability is negative.
#[must_use]
pub fn supports_image_prompts(
    link: &dyn Link,
    provider: Option<&str>,
    model: Option<&str>,
) -> bool {
    let (Some(provider), Some(model)) = (provider, model) else {
        return false;
    };
    let Ok(limits) = link.require(
        attachments::SERVICE_NAME,
        attachments::METHOD_IMAGE_LIMITS,
        &json!({}),
    ) else {
        return false;
    };
    let accepts_raster = limits
        .get("mediaTypes")
        .and_then(Value::as_array)
        .is_some_and(|types| {
            types.iter().any(|value| {
                value
                    .as_str()
                    .is_some_and(|mime| IMAGE_MEDIA_TYPES.contains(&mime))
            })
        });
    if !accepts_raster {
        return false;
    }
    match model_info(link, provider, model) {
        Ok(info) => info
            .input_modalities
            .is_some_and(|modalities| modalities.iter().any(|modality| modality == "image")),
        Err(_) => false,
    }
}

/// One validated inline image awaiting the durable batch write.
struct AdmittedImage {
    data: String,
    media_type: String,
}

/// Admits one ACP prompt into the ordered durable content.
///
/// # Errors
///
/// Returns the invalid-params category for caller-correctable content and
/// the internal category for store/route failures.
pub fn admit_prompt(
    link: &dyn Link,
    selection: Option<&Selection>,
    blocks: &[AcpContentBlock],
    image_enabled: bool,
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<Value>, AcpError> {
    let images = validate_blocks(blocks, image_enabled)?;
    if !images.is_empty() {
        if cancelled() {
            return Ok(Vec::new());
        }
        let refs = publish_images(link, selection, &images, cancelled)?;
        if refs.is_empty() {
            return Ok(Vec::new());
        }
        return rebuild_content(blocks, &refs);
    }
    rebuild_content(blocks, &[])
}

/// Validates every wire block before anything durable is written.
fn validate_blocks(
    blocks: &[AcpContentBlock],
    image_enabled: bool,
) -> Result<Vec<AdmittedImage>, AcpError> {
    let mut images: Vec<AdmittedImage> = Vec::new();
    for block in blocks {
        match block {
            AcpContentBlock::Text { .. } | AcpContentBlock::ResourceLink { .. } => {}
            AcpContentBlock::Image { data, mime_type } => {
                if !image_enabled {
                    return Err(AcpError::invalid(
                        "inline image prompts were not advertised by this connection",
                    ));
                }
                if !IMAGE_MEDIA_TYPES.contains(&mime_type.as_str()) {
                    return Err(AcpError::invalid(
                        "image mimeType must be image/png, image/jpeg, image/webp, or image/gif",
                    ));
                }
                let decoded = fr_wire::base64::decode_base64(data)
                    .map_err(|_error| AcpError::invalid("image data must be canonical base64"))?;
                if fr_wire::base64::encode_base64(&decoded) != *data {
                    return Err(AcpError::invalid("image data must be canonical base64"));
                }
                images.push(AdmittedImage {
                    data: data.clone(),
                    media_type: mime_type.clone(),
                });
            }
            AcpContentBlock::Audio { .. } => {
                return Err(AcpError::invalid("audio prompt content is not supported"));
            }
            AcpContentBlock::Resource { .. } => {
                return Err(AcpError::invalid(
                    "embedded resource prompt content is not supported",
                ));
            }
        }
    }
    Ok(images)
}

/// Publishes the validated image batch after the route check; an empty
/// answer means the admission was cancelled.
fn publish_images(
    link: &dyn Link,
    selection: Option<&Selection>,
    images: &[AdmittedImage],
    cancelled: &dyn Fn() -> bool,
) -> Result<Vec<Value>, AcpError> {
    // A composition without the attachment store cannot persist the
    // batch (the dsh `ctx.get('attachments')` absence).
    if link
        .require(
            attachments::SERVICE_NAME,
            attachments::METHOD_IMAGE_LIMITS,
            &json!({}),
        )
        .is_err()
    {
        return Err(AcpError::invalid("no attachment store is mounted"));
    }
    assert_image_route(link, selection)?;
    if cancelled() {
        return Ok(Vec::new());
    }
    let payload = json!({
        "images": images
            .iter()
            .map(|image| json!({ "data": image.data, "mediaType": image.media_type }))
            .collect::<Vec<_>>(),
    });
    let reply = link
        .require(
            attachments::SERVICE_NAME,
            attachments::METHOD_SAVE_IMAGES,
            &payload,
        )
        .map_err(|error| image_admission_error(&error))?;
    let Some(rows) = reply.get("refs").and_then(Value::as_array) else {
        return Err(AcpError::internal(
            "unable to persist the prompt image batch",
        ));
    };
    if rows.len() != images.len() {
        return Err(AcpError::internal(
            "unable to persist the prompt image batch",
        ));
    }
    if cancelled() {
        return Ok(Vec::new());
    }
    Ok(rows.clone())
}

/// Rebuilds the ordered durable content from the validated blocks.
fn rebuild_content(blocks: &[AcpContentBlock], refs: &[Value]) -> Result<Vec<Value>, AcpError> {
    let mut content: Vec<Value> = Vec::new();
    let mut pending_text = String::new();
    let mut image_index = 0_usize;
    for block in blocks {
        match block {
            AcpContentBlock::Text { text } => pending_text.push_str(text),
            AcpContentBlock::ResourceLink { name, uri, .. } => {
                let _ = std::fmt::Write::write_fmt(
                    &mut pending_text,
                    format_args!(
                        "\n[resource_link name={} uri={}]\n",
                        Value::String(name.clone()),
                        Value::String(uri.clone())
                    ),
                );
            }
            AcpContentBlock::Image { .. } => {
                if !pending_text.is_empty() {
                    content.push(json!({
                        "type": "text",
                        "text": std::mem::take(&mut pending_text),
                    }));
                }
                let Some(reference) = refs.get(image_index) else {
                    return Err(AcpError::internal("the image batch reply is short"));
                };
                image_index += 1;
                content.push(json!({ "type": "image", "attachment": reference }));
            }
            AcpContentBlock::Audio { .. } | AcpContentBlock::Resource { .. } => {}
        }
    }
    if !pending_text.is_empty() {
        content.push(json!({ "type": "text", "text": pending_text }));
    }
    let has_image = content
        .iter()
        .any(|block| block.get("type").and_then(Value::as_str) == Some("image"));
    let has_text = content.iter().any(|block| {
        block.get("type").and_then(Value::as_str) == Some("text")
            && block
                .get("text")
                .and_then(Value::as_str)
                .is_some_and(|text| !text.trim().is_empty())
    });
    if !has_image && !has_text {
        return Err(AcpError::invalid("empty prompt"));
    }
    Ok(content)
}

/// Requires the exact current route to declare image input.
fn assert_image_route(link: &dyn Link, selection: Option<&Selection>) -> Result<(), AcpError> {
    let Some(selection) = selection else {
        return Err(AcpError::invalid(
            "the current model route could not be resolved for image input",
        ));
    };
    let info = model_info(link, &selection.provider, &selection.model).map_err(|_error| {
        AcpError::internal("the current model route could not be verified for image input")
    })?;
    if !info
        .input_modalities
        .is_some_and(|modalities| modalities.iter().any(|modality| modality == "image"))
    {
        return Err(AcpError::invalid(format!(
            "model \"{}\" does not declare image input",
            selection.model
        )));
    }
    Ok(())
}

/// Classifies one `SAVE_IMAGES` refusal: an admission code is invalid
/// params with the store's message; anything else is internal.
fn image_admission_error(text: &str) -> AcpError {
    let parsed: Option<Value> = serde_json::from_str(text).ok();
    let Some(document) = parsed else {
        return AcpError::internal("unable to persist the prompt image batch");
    };
    let Some(error) = document.get("attachmentError") else {
        return AcpError::internal("unable to persist the prompt image batch");
    };
    let code = error
        .get("code")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let message = error
        .get("message")
        .and_then(Value::as_str)
        .unwrap_or("unable to persist the prompt image batch");
    if IMAGE_ADMISSION_CODES.contains(&code) {
        AcpError::invalid(message)
    } else {
        AcpError::internal(message)
    }
}

/// Translates one committed assistant block to ACP wire content; images
/// are re-read and integrity-verified before inline base64 delivery.
///
/// # Errors
///
/// Returns the internal failure when the attachment store is absent or
/// the object is unavailable/corrupt.
pub fn assistant_block_to_acp(
    link: &dyn Link,
    block: &ContentBlock,
) -> Result<Option<AcpContentBlock>, AcpError> {
    match block {
        ContentBlock::Known(KnownContentBlock::Text { text }) => {
            if text.is_empty() {
                return Ok(None);
            }
            Ok(Some(AcpContentBlock::Text { text: text.clone() }))
        }
        ContentBlock::Known(KnownContentBlock::Image { attachment, .. }) => {
            let reference = serde_json::to_value(attachment).map_err(|error| {
                AcpError::internal(format!("attachment encode failed: {error}"))
            })?;
            let reply = link
                .require(
                    attachments::SERVICE_NAME,
                    attachments::METHOD_READ_IMAGE,
                    &json!({ "ref": reference }),
                )
                .map_err(|_error| {
                    AcpError::internal(
                        "cannot deliver assistant image: the attachment is unavailable or corrupt",
                    )
                })?;
            let mime_type = reply
                .pointer("/ref/mediaType")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    AcpError::internal(
                        "cannot deliver assistant image: the attachment is unavailable or corrupt",
                    )
                })?
                .to_owned();
            let data = reply.get("data").and_then(Value::as_str).ok_or_else(|| {
                AcpError::internal(
                    "cannot deliver assistant image: the attachment is unavailable or corrupt",
                )
            })?;
            Ok(Some(AcpContentBlock::Image {
                data: data.to_owned(),
                mime_type,
            }))
        }
        _ => Ok(None),
    }
}

#[cfg(test)]
mod tests {
    use super::{admit_prompt, supports_image_prompts};
    use crate::link::ScriptedLink;
    use fr_wire::acp::AcpContentBlock;
    use fr_wire::services::{attachments, llm};
    use serde_json::json;
    use std::sync::Arc;

    fn png_data() -> String {
        fr_wire::base64::encode_base64(b"png-bytes")
    }

    fn link(image: bool, save_error: Option<&'static str>) -> Arc<ScriptedLink> {
        ScriptedLink::new(move |service, method, payload| {
            if service == attachments::SERVICE_NAME {
                return match method {
                    attachments::METHOD_IMAGE_LIMITS => Ok(json!({
                        "mediaTypes": ["image/png", "image/jpeg", "image/webp", "image/gif"]
                    })),
                    attachments::METHOD_SAVE_IMAGES => save_error.map_or_else(
                        || {
                            let images = payload["images"].as_array().cloned().unwrap_or_default();
                            let refs: Vec<_> = images
                                .iter()
                                .enumerate()
                                .map(|(index, _)| {
                                    json!({
                                        "attachmentId": format!("att-{index}"),
                                        "mediaType": "image/png",
                                        "bytes": 9,
                                        "width": 1,
                                        "height": 1
                                    })
                                })
                                .collect();
                            Ok(json!({ "refs": refs }))
                        },
                        |error| Err(error.to_owned()),
                    ),
                    attachments::METHOD_READ_IMAGE => Ok(json!({
                        "ref": {"attachmentId": "att-0", "mediaType": "image/png", "bytes": 9, "width": 1, "height": 1},
                        "data": super::tests::png_data()
                    })),
                    other => Err(format!("unexpected attachment method {other}")),
                };
            }
            if service == llm::SERVICE_NAME {
                return match method {
                    llm::METHOD_RESOLVE_MODEL_INFO => Ok(json!({
                        "provider": payload["provider"],
                        "id": payload["model"],
                        "name": "Model",
                        "inputModalities": if image { json!(["text", "image"]) } else { json!(["text"]) }
                    })),
                    other => Err(format!("unexpected llm method {other}")),
                };
            }
            Err(format!("unexpected service {service}"))
        })
    }

    #[test]
    fn text_and_resource_links_merge_in_wire_order() {
        let prompt = vec![
            AcpContentBlock::Text {
                text: "hello".to_owned(),
            },
            AcpContentBlock::ResourceLink {
                name: "file".to_owned(),
                uri: "file:///x".to_owned(),
                title: None,
                description: None,
                mime_type: None,
                size: None,
            },
            AcpContentBlock::Text {
                text: "world".to_owned(),
            },
        ];
        let content = admit_prompt(link(true, None).as_ref(), None, &prompt, true, &|| false)
            .expect("admission");
        assert_eq!(content.len(), 1);
        assert_eq!(
            content[0]["text"],
            "hello\n[resource_link name=\"file\" uri=\"file:///x\"]\nworld"
        );
    }

    #[test]
    fn images_require_the_advertised_capability_canonical_base64_and_route() {
        let image = AcpContentBlock::Image {
            data: png_data(),
            mime_type: "image/png".to_owned(),
        };
        let error = admit_prompt(
            link(true, None).as_ref(),
            None,
            std::slice::from_ref(&image),
            false,
            &|| false,
        )
        .expect_err("not advertised");
        assert!(!error.invalid || error.message.contains("were not advertised"));
        assert!(error.message.contains("were not advertised"), "{error:?}");

        let bad = AcpContentBlock::Image {
            data: "AA=A".to_owned(),
            mime_type: "image/png".to_owned(),
        };
        let error = admit_prompt(link(true, None).as_ref(), None, &[bad], true, &|| false)
            .expect_err("bad base64");
        assert!(error.message.contains("canonical base64"), "{error:?}");

        let selection = super::super::model_control::Selection {
            provider: "p".to_owned(),
            model: "m".to_owned(),
            reasoning_effort: None,
        };
        let error = admit_prompt(
            link(false, None).as_ref(),
            Some(&selection),
            std::slice::from_ref(&image),
            true,
            &|| false,
        )
        .expect_err("route without image");
        assert!(
            error.message.contains("does not declare image input"),
            "{error:?}"
        );

        let content = admit_prompt(
            link(true, None).as_ref(),
            Some(&selection),
            &[image],
            true,
            &|| false,
        )
        .expect("admission");
        assert_eq!(content[0]["type"], "image");
        assert_eq!(content[0]["attachment"]["attachmentId"], "att-0");
    }

    #[test]
    fn admission_codes_map_to_invalid_and_other_failures_to_internal() {
        let image = AcpContentBlock::Image {
            data: png_data(),
            mime_type: "image/png".to_owned(),
        };
        let selection = super::super::model_control::Selection {
            provider: "p".to_owned(),
            model: "m".to_owned(),
            reasoning_effort: None,
        };
        let refusal =
            r#"{"attachmentError":{"message":"Image is too large.","code":"IMAGE_TOO_LARGE"}}"#;
        let error = admit_prompt(
            link(true, Some(refusal)).as_ref(),
            Some(&selection),
            std::slice::from_ref(&image),
            true,
            &|| false,
        )
        .expect_err("too large");
        assert!(error.invalid);
        assert_eq!(error.message, "Image is too large.");
        let storage =
            r#"{"attachmentError":{"message":"disk full","code":"ATTACHMENT_WRITE_FAILED"}}"#;
        let error = admit_prompt(
            link(true, Some(storage)).as_ref(),
            Some(&selection),
            &[image],
            true,
            &|| false,
        )
        .expect_err("write failed");
        assert!(!error.invalid);
        assert_eq!(error.message, "disk full");
    }

    #[test]
    fn audio_resource_and_empty_prompts_are_refused() {
        let error = admit_prompt(
            link(true, None).as_ref(),
            None,
            &[AcpContentBlock::Audio {
                data: "AAAA".to_owned(),
                mime_type: "audio/wav".to_owned(),
            }],
            true,
            &|| false,
        )
        .expect_err("audio");
        assert!(error.message.contains("audio prompt content"), "{error:?}");
        let error = admit_prompt(
            link(true, None).as_ref(),
            None,
            &[AcpContentBlock::Text {
                text: "   ".to_owned(),
            }],
            true,
            &|| false,
        )
        .expect_err("empty");
        assert_eq!(error.message, "empty prompt");
    }

    #[test]
    fn image_capability_requires_limits_route_and_modality() {
        assert!(supports_image_prompts(
            link(true, None).as_ref(),
            Some("p"),
            Some("m")
        ));
        assert!(!supports_image_prompts(
            link(false, None).as_ref(),
            Some("p"),
            Some("m")
        ));
        assert!(!supports_image_prompts(
            link(true, None).as_ref(),
            None,
            Some("m")
        ));
    }

    #[test]
    fn assistant_images_read_back_from_the_attachment_store() {
        let block: fr_wire::content::ContentBlock = serde_json::from_value(json!({
            "type": "image",
            "attachment": {
                "attachmentId": "att-0",
                "mediaType": "image/png",
                "bytes": 9,
                "width": 1,
                "height": 1
            }
        }))
        .expect("the image block");
        let content = super::assistant_block_to_acp(link(true, None).as_ref(), &block)
            .expect("the attachment readback")
            .expect("the image content");
        match content {
            AcpContentBlock::Image { data, mime_type } => {
                assert_eq!(mime_type, "image/png");
                assert_eq!(data, png_data());
            }
            other => assert_eq!(
                other,
                AcpContentBlock::Image {
                    data: String::new(),
                    mime_type: String::new()
                },
                "the readback returns an image block"
            ),
        }
    }
}
