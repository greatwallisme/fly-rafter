// Rust guideline compliant 2026-11-07
//! The admission pipeline's unit tests (decode preflight, diagnostic
//! text, ordered projection).

use serde_json::json;

use super::{
    DecodedImage, contains_image, decode_image, image_diagnostic, is_admission_code,
    project_content,
};

#[test]
fn canonical_base64_accepts_only_the_durable_vocabulary() {
    // "QUJD" = "ABC" in canonical padded base64.
    let block = json!({ "type": "image", "mimeType": "image/png", "data": "QUJD" });
    assert_eq!(
        decode_image(&block, 0),
        Ok(DecodedImage {
            index: 0,
            data: "QUJD".to_owned(),
            media_type: "image/png".to_owned(),
        })
    );
    assert_eq!(
        decode_image(
            &json!({ "type": "image", "mimeType": "image/tiff", "data": "QUJD" }),
            0
        ),
        Err("the declared media type is not PNG, JPEG, WebP, or GIF")
    );
    // Unpadded aliases and whitespace reject (dsh CANONICAL_BASE64 shape).
    assert_eq!(
        decode_image(
            &json!({ "type": "image", "mimeType": "image/png", "data": "QUI" }),
            0
        ),
        Err("the image data is not canonical base64")
    );
    assert_eq!(
        decode_image(
            &json!({
                "type": "image",
                "mimeType": "image/png",
                "data": "Q U J D",
            }),
            0
        ),
        Err("the image data is not canonical base64")
    );
    assert_eq!(
        decode_image(
            &json!({ "type": "image", "mimeType": "image/png", "data": "QUI===" }),
            0
        ),
        Err("the image data is not canonical base64")
    );
    assert_eq!(
        decode_image(
            &json!({ "type": "image", "mimeType": "image/webp", "data": "QUJDRA==" }),
            2
        ),
        Ok(DecodedImage {
            index: 2,
            data: "QUJDRA==".to_owned(),
            media_type: "image/webp".to_owned(),
        })
    );
}

#[test]
fn contains_image_spots_declared_blocks_only() {
    assert!(!contains_image(&[json!({ "type": "text", "text": "x" })]));
    assert!(contains_image(&[
        json!({ "type": "text", "text": "x" }),
        json!({ "type": "image", "mimeType": "image/png", "data": "QUJD" }),
    ]));
    assert!(!contains_image(&[json!("primitive")]));
}

#[test]
fn diagnostics_carry_the_verbatim_shape() {
    let block = json!({ "type": "image", "mimeType": "image/gif", "data": "QUJD" });
    assert_eq!(
        image_diagnostic(&block, "model \"m\" does not declare image input"),
        "[image unavailable: image/gif; model \"m\" does not declare image input; raw image data remains available to programmatic callers]"
    );
    let untyped = json!({ "type": "image" });
    assert_eq!(
        image_diagnostic(&untyped, "r"),
        "[image unavailable: unknown media type; r; raw image data remains available to programmatic callers]"
    );
}

#[test]
fn projection_coalesces_runs_and_splits_at_images() {
    let content = [
        json!({ "type": "text", "text": "a" }),
        json!({ "type": "text", "text": "b" }),
        json!({ "type": "image", "mimeType": "image/png", "data": "QUJD" }),
        json!({ "type": "text", "text": "c" }),
        json!("primitive"),
        json!({ "type": "audio", "mimeType": "audio/wav" }),
    ];
    let projected = project_content(
        &content,
        "raw",
        |block, index| json!({ "type": "image-ref", "index": index, "mime": block["mimeType"] }),
    );
    assert_eq!(
        projected,
        [
            json!({ "type": "text", "text": "a\nb" }),
            json!({ "type": "image-ref", "index": 2, "mime": "image/png" }),
            json!({
                "type": "text",
                "text": "c\n[unsupported MCP content block: expected an object]\n[audio result unsupported: audio/wav; raw audio data remains available to programmatic callers]",
            }),
        ]
    );
}

#[test]
fn empty_projection_falls_back_to_the_notice() {
    let projected = project_content(&[], "raw-tool", |_block, _index| json!({}));
    assert_eq!(
        projected,
        [json!({ "type": "text", "text": "(raw-tool returned no model-visible content)" })]
    );
}

#[test]
fn admission_code_membership_matches_the_dsh_family() {
    assert!(is_admission_code("TOO_MANY_IMAGES"));
    assert!(is_admission_code("IMAGE_DIMENSION_TOO_LARGE"));
    assert!(!is_admission_code("ATTACHMENT_WRITE_FAILED"));
    assert!(!is_admission_code("BOGUS"));
}
