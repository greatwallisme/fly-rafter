//! SDK prompt-content admission (the dsh `durablePromptContent` twin).
//!
//! Inline image blocks `{type:'image', data, mimeType}` are admitted
//! through the durable attachment store before anything enters a
//! message, and every other block passes through verbatim. A
//! composition without the attachment store refuses image prompts
//! outright (the dsh `SDK image prompt requires an attachment store`).

use fr_wire::services::attachments;
use serde_json::{Value, json};

use crate::link::Link;

/// The raster formats the SDK protocol admits (the dsh
/// `SdkEncodedImageBlock.mimeType` union).
pub const IMAGE_MEDIA_TYPES: [&str; 4] = ["image/png", "image/jpeg", "image/webp", "image/gif"];

/// Whether one block is an inline encoded image (the dsh `encodedImage`
/// predicate: an image block that carries inline `data`; durable image
/// references pass through).
#[must_use]
pub fn encoded_image(block: &Value) -> bool {
    block.get("type").and_then(Value::as_str) == Some("image") && block.get("data").is_some()
}

/// Admits one prompt's content blocks into the ordered durable content:
/// the image batch is published first, then each inline image is
/// replaced by its durable reference while the rest ride verbatim.
///
/// # Errors
///
/// Returns the caller-correctable refusal text for malformed blocks and
/// the store/refusal text for admission failures.
pub fn admit_prompt_content(link: &dyn Link, blocks: &[Value]) -> Result<Vec<Value>, String> {
    let images: Vec<&Value> = blocks.iter().filter(|block| encoded_image(block)).collect();
    if images.is_empty() {
        return Ok(blocks.to_vec());
    }
    let refs = publish_images(link, &images)?;
    let mut next = 0_usize;
    let mut content = Vec::with_capacity(blocks.len());
    for block in blocks {
        if encoded_image(block) {
            let Some(reference) = refs.get(next) else {
                return Err("unable to persist the prompt image batch".to_owned());
            };
            next += 1;
            content.push(json!({ "type": "image", "attachment": reference }));
        } else {
            content.push(block.clone());
        }
    }
    Ok(content)
}

/// Publishes the validated image batch through the attachment store.
fn publish_images(link: &dyn Link, images: &[&Value]) -> Result<Vec<Value>, String> {
    let mut batch = Vec::with_capacity(images.len());
    for (index, image) in images.iter().enumerate() {
        let data = image
            .get("data")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("image block {index} requires string data"))?;
        let media_type = image
            .get("mimeType")
            .and_then(Value::as_str)
            .ok_or_else(|| format!("image block {index} requires a mimeType string"))?;
        if !IMAGE_MEDIA_TYPES.contains(&media_type) {
            return Err(
                "image mimeType must be image/png, image/jpeg, image/webp, or image/gif".to_owned(),
            );
        }
        batch.push(json!({ "data": data, "mediaType": media_type }));
    }
    // A composition without the attachment store cannot persist the
    // batch (the dsh `ctx.get('attachments')` absence read).
    if link
        .require(
            attachments::SERVICE_NAME,
            attachments::METHOD_IMAGE_LIMITS,
            &json!({}),
        )
        .is_err()
    {
        return Err("SDK image prompt requires an attachment store".to_owned());
    }
    let reply = link.require(
        attachments::SERVICE_NAME,
        attachments::METHOD_SAVE_IMAGES,
        &json!({ "images": batch }),
    )?;
    let Some(rows) = reply.get("refs").and_then(Value::as_array) else {
        return Err("unable to persist the prompt image batch".to_owned());
    };
    if rows.len() != images.len() {
        return Err("unable to persist the prompt image batch".to_owned());
    }
    Ok(rows.clone())
}

#[cfg(test)]
mod tests {
    use super::{admit_prompt_content, encoded_image};
    use serde_json::{Value, json};

    use crate::link::ScriptedLink;

    #[test]
    fn the_encoded_predicate_matches_only_inline_images() {
        assert!(encoded_image(&json!({ "type": "image", "data": "x" })));
        assert!(!encoded_image(
            &json!({ "type": "image", "attachment": {} })
        ));
        assert!(!encoded_image(&json!({ "type": "text", "data": "x" })));
    }

    #[test]
    fn blocks_without_images_pass_through_verbatim() {
        let link = ScriptedLink::new(|service, _method, _payload| {
            Err(format!("service {service} must not be called"))
        });
        let blocks = vec![json!({ "type": "text", "text": "hello" })];
        let content = admit_prompt_content(link.as_ref(), &blocks).expect("text only");
        assert_eq!(content, blocks);
        assert!(link.calls().is_empty(), "no store call for text");
    }

    #[test]
    fn image_blocks_are_replaced_by_their_durable_references_in_order() {
        let link = ScriptedLink::new(|service, method, _payload| {
            if service == "attachments"
                && method == fr_wire::services::attachments::METHOD_SAVE_IMAGES
            {
                return Ok(json!({ "refs": [{ "id": "r1" }, { "id": "r2" }] }));
            }
            Ok(json!({}))
        });
        let blocks = vec![
            json!({ "type": "text", "text": "a" }),
            json!({ "type": "image", "data": "AA", "mimeType": "image/png" }),
            json!({ "type": "image", "data": "BB", "mimeType": "image/jpeg" }),
        ];
        let content = admit_prompt_content(link.as_ref(), &blocks).expect("admitted");
        assert_eq!(content[0], json!({ "type": "text", "text": "a" }));
        assert_eq!(
            content[1],
            json!({ "type": "image", "attachment": { "id": "r1" } })
        );
        assert_eq!(
            content[2],
            json!({ "type": "image", "attachment": { "id": "r2" } })
        );
    }

    #[test]
    fn an_unsupported_media_type_refuses_before_any_store_call() {
        let link = ScriptedLink::new(|_service, _method, _payload| Ok(json!({})));
        let blocks = vec![json!({ "type": "image", "data": "AA", "mimeType": "image/bmp" })];
        let error = admit_prompt_content(link.as_ref(), &blocks).expect_err("refused mime");
        assert!(error.contains("image/png, image/jpeg"), "{error}");
        assert!(
            !link.calls().iter().any(|(service, method, _)| *method
                == fr_wire::services::attachments::METHOD_SAVE_IMAGES
                && service == "attachments"),
            "no batch write before validation passes"
        );
    }

    #[test]
    fn a_missing_attachment_store_refuses_with_the_verbatim_wording() {
        let link = ScriptedLink::new(|service, _method, _payload| {
            Err(format!("service {service} is not scripted"))
        });
        let blocks = vec![json!({ "type": "image", "data": "AA", "mimeType": "image/png" })];
        let error = admit_prompt_content(link.as_ref(), &blocks).expect_err("no store");
        assert_eq!(error, "SDK image prompt requires an attachment store");
    }

    #[test]
    fn a_short_batch_reply_refuses() {
        let link = ScriptedLink::new(|service, method, _payload| {
            if method == fr_wire::services::attachments::METHOD_SAVE_IMAGES {
                return Ok(json!({ "refs": [{ "id": "r1" }] }));
            }
            let _ = service;
            Ok(json!({}))
        });
        let blocks = vec![
            json!({ "type": "image", "data": "AA", "mimeType": "image/png" }),
            json!({ "type": "image", "data": "BB", "mimeType": "image/png" }),
        ];
        let error = admit_prompt_content(link.as_ref(), &blocks).expect_err("short batch");
        assert!(error.contains("unable to persist"), "{error}");
    }

    #[test]
    fn the_limit_probe_answers_presence_only() {
        let link = ScriptedLink::new(|_service, _method, _payload| Ok(Value::Null));
        let blocks = vec![json!({ "type": "image", "data": "AA", "mimeType": "image/png" })];
        let error = admit_prompt_content(link.as_ref(), &blocks).expect_err("null reply");
        assert!(error.contains("unable to persist"), "{error}");
    }
}
