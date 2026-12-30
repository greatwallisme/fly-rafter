// Rust guideline compliant 2026-12-30
//! The Office request/result vocabulary (dsh `office-kit/src/types.ts`).

use serde::{Deserialize, Serialize};
use serde_json::Value;

/// Binary Office and Office Open XML formats accepted by previews,
/// image rendering, and format conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OfficeExtension {
    /// Legacy Word.
    Doc,
    /// Office Open XML Word.
    Docx,
    /// Legacy Excel.
    Xls,
    /// Office Open XML Excel.
    Xlsx,
    /// Legacy `PowerPoint`.
    Ppt,
    /// Office Open XML `PowerPoint`.
    Pptx,
}

impl OfficeExtension {
    /// Parses one lowercase extension word.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "doc" => Some(Self::Doc),
            "docx" => Some(Self::Docx),
            "xls" => Some(Self::Xls),
            "xlsx" => Some(Self::Xlsx),
            "ppt" => Some(Self::Ppt),
            "pptx" => Some(Self::Pptx),
            _ => None,
        }
    }

    /// The lowercase extension word.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Doc => "doc",
            Self::Docx => "docx",
            Self::Xls => "xls",
            Self::Xlsx => "xlsx",
            Self::Ppt => "ppt",
            Self::Pptx => "pptx",
        }
    }
}

/// Foreground previews and explicit QA precede speculative background work.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum OfficeKitPriority {
    /// Requested preview/QA work.
    Foreground,
    /// Speculative prewarming.
    Background,
}

impl OfficeKitPriority {
    /// Parses the wire priority word (accepts the retired `interactive`
    /// spelling as foreground for older clients).
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "foreground" | "interactive" => Some(Self::Foreground),
            "background" => Some(Self::Background),
            _ => None,
        }
    }
}

/// Image rendering backend.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DocumentRenderer {
    /// `LibreOffice` Kit (unavailable in this distribution).
    Libreoffice,
    /// Poppler `pdfinfo`/`pdftoppm` (PDF only).
    Poppler,
}

impl DocumentRenderer {
    /// Parses one renderer word.
    #[must_use]
    pub fn parse(word: &str) -> Option<Self> {
        match word {
            "libreoffice" => Some(Self::Libreoffice),
            "poppler" => Some(Self::Poppler),
            _ => None,
        }
    }

    /// The wire word.
    #[must_use]
    pub const fn word(self) -> &'static str {
        match self {
            Self::Libreoffice => "libreoffice",
            Self::Poppler => "poppler",
        }
    }
}

/// Authorized source metadata and its deferred bounded read (the fr wire
/// form: the kit reads through the shared `fs` service).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct OfficeSource {
    /// Authorized source locator (scope and canonical path encoding).
    pub key: String,
    /// Authorized source version.
    pub version: String,
    /// Authorized stat size; omission reserves the full input limit.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// Path to read through the `fs` service.
    pub path: String,
    /// Optional cwd for resolving a relative path.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
}

/// One admitted operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum OfficeOperation {
    /// Convert Office bytes to PDF.
    Pdf,
    /// Render selected pages, slides, or worksheet areas.
    Images {
        /// Backend resolved before admission.
        renderer: DocumentRenderer,
        /// Distinct one-based pages or slides.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        pages: Option<Vec<u64>>,
        /// Exact worksheet name.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sheet: Option<String>,
        /// A1 range inside the sheet.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        range: Option<String>,
        /// Raster resolution.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        dpi: Option<u32>,
        /// Maximum images returned.
        max_images: u64,
        /// Maximum pixels per image.
        max_pixels: u64,
        /// Maximum width and height per image.
        max_dimension: u64,
        /// Maximum total PNG bytes.
        max_bytes: u64,
    },
    /// Convert one document to another format.
    Convert {
        /// Output format.
        format: String,
        /// Exact worksheet name for CSV output.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        sheet: Option<String>,
    },
    /// Recalculate every formula of one workbook.
    Recalculate {
        /// Output workbook format.
        format: String,
    },
}

/// One rendered PNG and the document location it shows.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficeImage {
    /// Complete PNG bytes.
    pub png: Vec<u8>,
    /// Image width in pixels.
    pub width: u32,
    /// Image height in pixels.
    pub height: u32,
    /// One-based page or slide.
    pub page: Option<u64>,
    /// Worksheet name for worksheet areas.
    pub sheet: Option<String>,
    /// A1 rectangle for worksheet areas.
    pub range: Option<String>,
}

/// Complete output of one operation (before the cache key/generation
/// decoration).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum OfficeOperationOutput {
    /// Complete PDF bytes.
    Pdf {
        /// PDF bytes.
        pdf: Vec<u8>,
        /// Missing font families.
        missing_fonts: Vec<String>,
    },
    /// Rendered images in document order.
    Images {
        /// Images in document order.
        images: Vec<OfficeImage>,
        /// Page/slide/visible worksheet count.
        page_count: u64,
        /// Raster resolution used.
        dpi: u32,
        /// Missing font families.
        missing_fonts: Vec<String>,
    },
    /// Complete converted or recalculated file bytes.
    File {
        /// Complete output bytes.
        data: Vec<u8>,
        /// Output page count when the converter reports one.
        page_count: Option<u64>,
        /// Missing font families.
        missing_fonts: Vec<String>,
    },
}

impl OfficeOperationOutput {
    /// Total retained bytes of this output.
    #[must_use]
    pub fn bytes(&self) -> u64 {
        match self {
            Self::Pdf { pdf, .. } => u64::try_from(pdf.len()).unwrap_or(u64::MAX),
            Self::Images { images, .. } => images
                .iter()
                .map(|image| u64::try_from(image.png.len()).unwrap_or(u64::MAX))
                .sum(),
            Self::File { data, .. } => u64::try_from(data.len()).unwrap_or(u64::MAX),
        }
    }

    /// Independent copy of every byte array and list.
    #[must_use]
    pub fn copy(&self) -> Self {
        match self {
            Self::Pdf { pdf, missing_fonts } => Self::Pdf {
                pdf: pdf.clone(),
                missing_fonts: missing_fonts.clone(),
            },
            Self::Images {
                images,
                page_count,
                dpi,
                missing_fonts,
            } => Self::Images {
                images: images.clone(),
                page_count: *page_count,
                dpi: *dpi,
                missing_fonts: missing_fonts.clone(),
            },
            Self::File {
                data,
                page_count,
                missing_fonts,
            } => Self::File {
                data: data.clone(),
                page_count: *page_count,
                missing_fonts: missing_fonts.clone(),
            },
        }
    }
}

/// One stored output with its converter-owned identity.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StoredOutput {
    /// The complete output.
    pub output: OfficeOperationOutput,
    /// Converter content identity.
    pub cache_key: String,
    /// Provider lifetime.
    pub generation: String,
}

impl StoredOutput {
    /// Independent copy of every byte array and list.
    #[must_use]
    pub fn copy(&self) -> Self {
        Self {
            output: self.output.copy(),
            cache_key: self.cache_key.clone(),
            generation: self.generation.clone(),
        }
    }
}

/// Result of `renderImages`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficeImageResult {
    /// Images in document order.
    pub images: Vec<OfficeImage>,
    /// Page/slide/visible worksheet count.
    pub page_count: u64,
    /// Raster resolution used.
    pub dpi: u32,
    /// Missing font families.
    pub missing_fonts: Vec<String>,
    /// Backend that rendered the images.
    pub renderer: DocumentRenderer,
}

/// Result of `convertTo` / `recalculate`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficeFileResult {
    /// Absolute Host path of the saved file.
    pub path: String,
    /// Complete file bytes.
    pub bytes: u64,
    /// Page count when reported.
    pub page_count: Option<u64>,
    /// Missing font families.
    pub missing_fonts: Vec<String>,
}

/// Result of `convert`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficeKitResult {
    /// Complete PDF bytes.
    pub pdf: Vec<u8>,
    /// Missing font families.
    pub missing_fonts: Vec<String>,
    /// Converter content identity.
    pub cache_key: String,
    /// Provider lifetime.
    pub generation: String,
}

/// One wire image entry (base64 PNG).
#[must_use]
pub fn image_to_wire(image: &OfficeImage) -> Value {
    let mut value = serde_json::json!({
        "png": fr_wire::base64::encode_base64(&image.png),
        "width": image.width,
        "height": image.height,
    });
    if let Some(object) = value.as_object_mut() {
        if let Some(page) = image.page {
            object.insert("page".to_owned(), serde_json::json!(page));
        }
        if let Some(sheet) = &image.sheet {
            object.insert("sheet".to_owned(), serde_json::json!(sheet));
        }
        if let Some(range) = &image.range {
            object.insert("range".to_owned(), serde_json::json!(range));
        }
    }
    value
}
