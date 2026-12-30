// Rust guideline compliant 2026-12-30
//! The Office tool descriptions, parameter tables, and output schemas
//! (dsh `tool-document/src/index.ts` catalog-verbatim).

use serde_json::{Value, json};

/// `document_render` description.
pub const RENDER_DESCRIPTION: &str =
    "Render document pages, slides, or worksheet areas as images you can view.";
/// `document_convert` description.
pub const CONVERT_DESCRIPTION: &str = "Convert a document to another format. Return a temporary file to copy to its destination with the shell.";
/// `document_recalculate` description.
pub const RECALCULATE_DESCRIPTION: &str = "Recalculate spreadsheet formulas. Return a temporary workbook to copy to its destination with the shell.";

/// `document_render` parameters.
#[must_use]
pub fn render_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "input": {
                "type": "string",
                "description": "Path to doc, docx, odt, xls, xlsx, ods, ppt, pptx, odp, or pdf; not modified.",
            },
            "pages": {
                "type": "array",
                "items": { "type": "integer" },
                "description": "Distinct one-based pages or slides; omit for all. Spreadsheets use sheet and range instead.",
            },
            "sheet": {
                "type": "string",
                "description": "Exact worksheet name; omit to render every visible sheet.",
            },
            "range": {
                "type": "string",
                "description": "A1 range, such as A1:H40; requires sheet. Omit for the used area.",
            },
            "dpi": {
                "type": "integer",
                "description": "Resolution from 24 to 600; default 144.",
            },
            "renderer": {
                "type": "string",
                "enum": ["libreoffice", "poppler"],
                "description": "Rendering backend; omit to use the first available for this file type. poppler renders pdf only.",
            },
        },
        "required": ["input"],
    })
}

/// `document_convert` parameters.
#[must_use]
pub fn convert_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "input": {
                "type": "string",
                "description": "Path to doc, docx, odt, xls, xlsx, ods, ppt, pptx, or odp; not modified.",
            },
            "format": {
                "type": "string",
                "enum": ["pdf", "docx", "odt", "txt", "xlsx", "ods", "csv", "pptx", "odp"],
                "description": "Word: pdf, docx, odt, txt. Excel: pdf, xlsx, ods, csv. PowerPoint: pdf, pptx, odp.",
            },
            "sheet": {
                "type": "string",
                "description": "Exact worksheet name for CSV only; required when the workbook has several sheets.",
            },
        },
        "required": ["input", "format"],
    })
}

/// `document_recalculate` parameters.
#[must_use]
pub fn recalculate_parameters() -> Value {
    json!({
        "type": "object",
        "properties": {
            "input": {
                "type": "string",
                "description": "Path to an xls, xlsx, or ods workbook; not modified.",
            },
            "format": {
                "type": "string",
                "enum": ["xlsx", "ods"],
                "description": "Output workbook format.",
            },
        },
        "required": ["input", "format"],
    })
}

fn missing_fonts_schema() -> Value {
    json!({ "type": "array", "items": { "type": "string" } })
}

fn image_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "page": { "type": "integer" },
            "sheet": { "type": "string" },
            "range": { "type": "string" },
            "attachmentId": { "type": "string" },
            "mediaType": { "type": "string", "enum": ["image/png", "image/jpeg", "image/webp"] },
            "bytes": { "type": "integer" },
            "width": { "type": "integer" },
            "height": { "type": "integer" },
            "originalDimensions": {
                "type": "object",
                "additionalProperties": false,
                "properties": {
                    "width": { "type": "integer" },
                    "height": { "type": "integer" },
                },
                "required": ["width", "height"],
            },
        },
        "required": ["attachmentId", "mediaType", "bytes", "width", "height"],
    })
}

/// `document_render` output schema.
#[must_use]
pub fn render_output_schema() -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "operation": { "type": "string", "const": "render" },
            "path": { "type": "string", "description": "Canonical absolute input path." },
            "pageCount": { "type": "integer", "description": "Pages or slides of a document, or visible worksheets." },
            "dpi": { "type": "integer" },
            "images": { "type": "array", "items": image_schema() },
            "missingFonts": missing_fonts_schema(),
            "renderer": { "type": "string", "enum": ["libreoffice", "poppler"] },
        },
        "required": ["operation", "path", "pageCount", "dpi", "images", "missingFonts", "renderer"],
    })
}

/// `document_convert` output schema.
#[must_use]
pub fn convert_output_schema() -> Value {
    file_output_schema(
        "convert",
        &[
            "pdf", "docx", "odt", "txt", "xlsx", "ods", "csv", "pptx", "odp",
        ],
    )
}

/// `document_recalculate` output schema.
#[must_use]
pub fn recalculate_output_schema() -> Value {
    file_output_schema("recalculate", &["xlsx", "ods"])
}

fn file_output_schema(operation: &str, formats: &[&str]) -> Value {
    json!({
        "type": "object",
        "additionalProperties": false,
        "properties": {
            "operation": { "type": "string", "const": operation },
            "path": { "type": "string", "description": "Canonical absolute input path." },
            "file": { "type": "string", "description": "Absolute path of the temporary output file." },
            "format": { "type": "string", "enum": formats },
            "bytes": { "type": "integer" },
            "pageCount": { "type": "integer", "description": "Page count the converter reports for the output." },
            "missingFonts": missing_fonts_schema(),
        },
        "required": ["operation", "path", "file", "format", "bytes", "missingFonts"],
    })
}
