// Rust guideline compliant 2026-12-30
//! Canonical Office tool results and their model-facing content (dsh
//! `tool-document/src/content.ts` 1:1).

use serde_json::{Value, json};

fn fonts_line(missing_fonts: &[String]) -> String {
    if missing_fonts.is_empty() {
        String::new()
    } else {
        format!(
            "\nFonts not installed and substituted: {}.",
            missing_fonts.join(", ")
        )
    }
}

fn location(image: &Value) -> String {
    if let Some(page) = image.get("page").and_then(Value::as_u64) {
        return format!("Page {page}");
    }
    let Some(sheet) = image.get("sheet").and_then(Value::as_str) else {
        return "Image".to_owned();
    };
    image.get("range").and_then(Value::as_str).map_or_else(
        || format!("Sheet \"{sheet}\""),
        |range| format!("Sheet \"{sheet}\" {range}"),
    )
}

/// Projects one render value into a summary, then one label and image per
/// rendered page or area (dsh `renderImagesContent`).
#[must_use]
pub fn render_images_content(value: &Value) -> Vec<Value> {
    let path = value
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let page_count = value.get("pageCount").and_then(Value::as_u64).unwrap_or(0);
    let dpi = value.get("dpi").and_then(Value::as_u64).unwrap_or(0);
    let renderer = value
        .get("renderer")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let missing: Vec<String> = value
        .get("missingFonts")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    let images = value
        .get("images")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let count = images.len();
    let plural = if count == 1 { "" } else { "s" };
    let mut blocks = vec![json!({
        "type": "text",
        "text": format!(
            "Rendered {count} image{plural} of {path} ({page_count} in the document) at {dpi} DPI with {renderer}.{}",
            fonts_line(&missing)
        ),
    })];
    for image in &images {
        let width = image.get("width").and_then(Value::as_u64).unwrap_or(0);
        let height = image.get("height").and_then(Value::as_u64).unwrap_or(0);
        blocks.push(json!({
            "type": "text",
            "text": format!("{}: {width}x{height} px", location(image)),
        }));
        let attachment = json!({
            "attachmentId": image.get("attachmentId").cloned().unwrap_or(Value::Null),
            "mediaType": image.get("mediaType").cloned().unwrap_or(Value::Null),
            "bytes": image.get("bytes").cloned().unwrap_or(Value::Null),
            "width": image.get("width").cloned().unwrap_or(Value::Null),
            "height": image.get("height").cloned().unwrap_or(Value::Null),
        });
        let mut attachment = attachment;
        if let Some(original) = image
            .get("originalDimensions")
            .filter(|value| !value.is_null())
            && let Some(object) = attachment.as_object_mut()
        {
            object.insert("originalDimensions".to_owned(), original.clone());
        }
        blocks.push(json!({ "type": "image", "attachment": attachment }));
    }
    blocks
}

/// Projects one conversion or recalculation into its temporary file and the
/// copy instruction (dsh `renderFileContent`).
#[must_use]
pub fn render_file_content(value: &Value) -> Vec<Value> {
    let operation = value
        .get("operation")
        .and_then(Value::as_str)
        .unwrap_or("convert");
    let verb = if operation == "convert" {
        "Converted"
    } else {
        "Recalculated"
    };
    let path = value
        .get("path")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let format = value
        .get("format")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let bytes = value.get("bytes").and_then(Value::as_u64).unwrap_or(0);
    let file = value
        .get("file")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let pages = value
        .get("pageCount")
        .and_then(Value::as_u64)
        .map(|count| {
            let plural = if count == 1 { "" } else { "s" };
            format!(", {count} page{plural}")
        })
        .unwrap_or_default();
    let missing: Vec<String> = value
        .get("missingFonts")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(Value::as_str)
                .map(str::to_owned)
                .collect()
        })
        .unwrap_or_default();
    vec![json!({
        "type": "text",
        "text": format!(
            "{verb} {path} to {format} ({bytes} bytes{pages}): {file}\nCopy this temporary file to its destination with the shell now; it may be deleted after a retention period or to free space, and it is deleted when this conversation ends.{}",
            fonts_line(&missing)
        ),
    })]
}
