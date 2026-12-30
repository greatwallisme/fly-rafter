// Rust guideline compliant 2026-12-30
//! Office document families, accepted formats, and input-dependent
//! argument rules (dsh `tool-document/src/formats.ts` 1:1).

use crate::error::BodyError;

/// Operation requested by one Office tool call.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfficeOperationName {
    /// Render document pages or worksheet areas.
    Render,
    /// Convert a document to another format.
    Convert,
    /// Recalculate spreadsheet formulas.
    Recalculate,
}

impl OfficeOperationName {
    /// The operation verb.
    #[must_use]
    pub const fn verb(self) -> &'static str {
        match self {
            Self::Render => "render",
            Self::Convert => "convert",
            Self::Recalculate => "recalculate",
        }
    }
}

/// Document family selected by an input extension.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfficeFamily {
    /// Word-processing documents.
    Text,
    /// Spreadsheets.
    Spreadsheet,
    /// Presentations.
    Presentation,
    /// PDF input.
    Pdf,
}

/// Model-facing Office tool name.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OfficeToolName {
    /// `document_render`.
    Render,
    /// `document_convert`.
    Convert,
    /// `document_recalculate`.
    Recalculate,
}

impl OfficeToolName {
    /// The model-facing tool name.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Render => "document_render",
            Self::Convert => "document_convert",
            Self::Recalculate => "document_recalculate",
        }
    }
}

/// Arguments for rendering document pages or worksheet areas.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficeRenderArgs {
    /// Input path.
    pub input: String,
    /// Distinct one-based pages or slides.
    pub pages: Option<Vec<u64>>,
    /// Exact worksheet name.
    pub sheet: Option<String>,
    /// A1 range inside the sheet.
    pub range: Option<String>,
    /// Raster resolution.
    pub dpi: Option<i64>,
    /// Backend word (`libreoffice` or `poppler`).
    pub renderer: Option<String>,
}

/// Arguments for converting a document.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficeConvertArgs {
    /// Input path.
    pub input: String,
    /// Output format.
    pub format: String,
    /// Exact worksheet name for CSV output.
    pub sheet: Option<String>,
}

/// Arguments for recalculating a workbook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficeRecalculateArgs {
    /// Input path.
    pub input: String,
    /// Output workbook format.
    pub format: String,
}

/// Conversion outputs per input family.
#[must_use]
pub const fn conversion_outputs(family: OfficeFamily) -> &'static [&'static str] {
    match family {
        OfficeFamily::Text => &["pdf", "docx", "odt", "txt"],
        OfficeFamily::Spreadsheet => &["pdf", "xlsx", "ods", "csv"],
        OfficeFamily::Presentation => &["pdf", "pptx", "odp"],
        OfficeFamily::Pdf => &[],
    }
}

/// Refuses argument keys the called tool does not declare.
///
/// # Errors
///
/// `ToolArgsError` naming the undeclared key and the Office tools that
/// accept it.
pub fn check_parameter_names(
    tool: OfficeToolName,
    args: &serde_json::Value,
) -> Result<(), BodyError> {
    let declared: &[(&OfficeToolName, &[&str])] = &[
        (
            &OfficeToolName::Render,
            &["input", "pages", "sheet", "range", "dpi", "renderer"],
        ),
        (&OfficeToolName::Convert, &["input", "format", "sheet"]),
        (&OfficeToolName::Recalculate, &["input", "format"]),
    ];
    let Some(object) = args.as_object() else {
        return Ok(());
    };
    for key in object.keys() {
        let own = declared
            .iter()
            .find(|(name, _)| **name == tool)
            .is_some_and(|(_, names)| names.contains(&key.as_str()));
        if own {
            continue;
        }
        let owners: Vec<&str> = declared
            .iter()
            .filter(|(_, names)| names.contains(&key.as_str()))
            .map(|(name, _)| name.as_str())
            .collect();
        let message = if owners.is_empty() {
            format!("{} does not accept {key}", tool.as_str())
        } else {
            format!("{key} applies only to {}", owners.join(" or "))
        };
        return Err(BodyError::tool_args(&[message]));
    }
    Ok(())
}

/// Lowercase file extension of a path without its dot.
#[must_use]
pub fn extension_of(path: &str) -> String {
    let name = path.rsplit(['/', '\\']).next().unwrap_or(path);
    match name.rfind('.') {
        Some(dot) if dot > 0 => name[dot + 1..].to_ascii_lowercase(),
        _ => String::new(),
    }
}

/// Selects the document family of an input for one operation.
///
/// # Errors
///
/// `ToolArgsError` naming the accepted formats when the operation does not
/// accept this input.
pub fn input_family(operation: OfficeOperationName, path: &str) -> Result<OfficeFamily, BodyError> {
    let extension = extension_of(path);
    let family = match extension.as_str() {
        "doc" | "docx" | "odt" => Some(OfficeFamily::Text),
        "xls" | "xlsx" | "ods" => Some(OfficeFamily::Spreadsheet),
        "ppt" | "pptx" | "odp" => Some(OfficeFamily::Presentation),
        "pdf" => Some(OfficeFamily::Pdf),
        _ => None,
    };
    if operation == OfficeOperationName::Recalculate {
        if family != Some(OfficeFamily::Spreadsheet) {
            return Err(BodyError::tool_args(&[format!(
                "cannot recalculate \"{path}\": recalculate accepts xls, xlsx, or ods workbooks"
            )]));
        }
        return Ok(OfficeFamily::Spreadsheet);
    }
    if family.is_none()
        || (family == Some(OfficeFamily::Pdf) && operation == OfficeOperationName::Convert)
    {
        let accepted = if operation == OfficeOperationName::Render {
            "doc, docx, odt, xls, xlsx, ods, ppt, pptx, odp, or pdf"
        } else {
            "doc, docx, odt, xls, xlsx, ods, ppt, pptx, or odp"
        };
        return Err(BodyError::tool_args(&[format!(
            "cannot {} \"{path}\": {} accepts {accepted} files",
            operation.verb(),
            operation.verb()
        )]));
    }
    Ok(family.unwrap_or(OfficeFamily::Pdf))
}

/// Checks render selections the tool schema subset cannot express.
///
/// # Errors
///
/// `ToolArgsError` naming the misplaced or malformed argument.
pub fn check_render_arguments(
    args: &OfficeRenderArgs,
    family: OfficeFamily,
) -> Result<(), BodyError> {
    if let Some(pages) = &args.pages {
        if family == OfficeFamily::Spreadsheet {
            return Err(BodyError::tool_args(&[
                "pages does not apply to spreadsheets; select sheet and range instead".to_owned(),
            ]));
        }
        let mut seen = std::collections::HashSet::new();
        if pages.is_empty()
            || pages.iter().any(|page| *page < 1)
            || !pages.iter().all(|page| seen.insert(*page))
        {
            return Err(BodyError::tool_args(&[
                "pages must list distinct one-based page numbers".to_owned(),
            ]));
        }
    }
    if family != OfficeFamily::Spreadsheet && args.sheet.is_some() {
        return Err(BodyError::tool_args(&[
            "sheet applies only to spreadsheets".to_owned(),
        ]));
    }
    if args.range.is_some() && args.sheet.is_none() {
        return Err(BodyError::tool_args(&["range requires sheet".to_owned()]));
    }
    if args
        .sheet
        .as_ref()
        .is_some_and(|sheet| sheet.trim().is_empty())
    {
        return Err(BodyError::tool_args(&[
            "sheet must be an exact worksheet name".to_owned(),
        ]));
    }
    if let Some(dpi) = args.dpi
        && !(24..=600).contains(&dpi)
    {
        return Err(BodyError::tool_args(&[
            "dpi must be an integer from 24 to 600".to_owned(),
        ]));
    }
    if args.renderer.as_deref() == Some("poppler") && family != OfficeFamily::Pdf {
        return Err(BodyError::tool_args(&[
            "renderer poppler renders only pdf; omit renderer or choose libreoffice".to_owned(),
        ]));
    }
    Ok(())
}

/// Checks conversion formats and worksheet selection against the input family.
///
/// # Errors
///
/// `ToolArgsError` naming the formats available for this input.
pub fn check_conversion_arguments(
    args: &OfficeConvertArgs,
    family: OfficeFamily,
) -> Result<(), BodyError> {
    let accepted = conversion_outputs(family);
    if !accepted.contains(&args.format.as_str()) {
        return Err(BodyError::tool_args(&[format!(
            "cannot convert \"{}\" to {}: this file converts to {}",
            args.input,
            args.format,
            accepted.join(", ")
        )]));
    }
    if args.sheet.is_some() && args.format != "csv" {
        return Err(BodyError::tool_args(&[
            "sheet applies only to CSV conversion".to_owned(),
        ]));
    }
    if args
        .sheet
        .as_ref()
        .is_some_and(|sheet| sheet.trim().is_empty())
    {
        return Err(BodyError::tool_args(&[
            "sheet must be an exact worksheet name".to_owned(),
        ]));
    }
    Ok(())
}
