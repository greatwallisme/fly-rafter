// Rust guideline compliant 2026-12-30
//! The shared Office provider (dsh `OfficeKit`): request validation,
//! renderer selection, output-store ownership, and the queue wiring.

use std::sync::Arc;

use serde_json::{Value, json};

use crate::config::Config;
use crate::error::{OfficeKitError, OfficeKitErrorCode, WireError};
use crate::fs_seam::FsSeam;
use crate::outputs::{OutputStore, OutputStoreOptions};
use crate::poppler::{locate_poppler, render_pdf};
use crate::queue::{Convert, Queue, QueueRequest};
use crate::types::{
    DocumentRenderer, OfficeExtension, OfficeFileResult, OfficeImageResult, OfficeKitPriority,
    OfficeKitResult, OfficeOperation, OfficeOperationOutput, OfficeSource,
};

/// The dsh LibreOffice-unavailable message (verbatim composition).
pub const LIBREOFFICE_UNAVAILABLE: &str = "LibreOffice Kit is not installed. This deployment does not provide LibreOffice Kit; install or enable it as this deployment requires, then retry.";
/// The dsh LibreOffice-editor-unavailable message (verbatim composition).
pub const LIBREOFFICE_EDITOR_UNAVAILABLE: &str = "LibreOffice Kit editor is not installed. This deployment does not provide LibreOffice Kit; install or enable it as this deployment requires, then retry.";

/// The conversion engine over the provider configuration.
struct Engine {
    config: Config,
}

impl Convert for Engine {
    fn convert(
        &self,
        bytes: &[u8],
        _extension: &str,
        operation: &OfficeOperation,
        cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<OfficeOperationOutput, OfficeKitError> {
        match operation {
            OfficeOperation::Images {
                renderer: DocumentRenderer::Poppler,
                ..
            } => {
                let tools =
                    locate_poppler(&self.config.poppler_pdftoppm, &self.config.poppler_pdfinfo)?;
                render_pdf(&tools, bytes, operation, self.config.timeout_ms, cancelled)
            }
            _ => Err(OfficeKitError::unavailable(LIBREOFFICE_UNAVAILABLE)),
        }
    }
}

/// One conversion request (the dsh `OfficeKitRequest`).
#[derive(Debug, Clone)]
pub struct ConvertRequest {
    /// Input extension word.
    pub extension: String,
    /// Scheduling priority.
    pub priority: OfficeKitPriority,
    /// Authorized source.
    pub source: OfficeSource,
}

/// One image-rendering request (the dsh `OfficeImagesRequest`).
#[derive(Debug, Clone)]
pub struct RenderImagesRequest {
    /// Input extension word (Office, `OpenDocument`, or PDF).
    pub extension: String,
    /// Authorized source.
    pub source: OfficeSource,
    /// Requested renderer, or `None` for the configured order.
    pub renderer: Option<DocumentRenderer>,
    /// Distinct one-based pages or slides.
    pub pages: Option<Vec<u64>>,
    /// Exact worksheet name.
    pub sheet: Option<String>,
    /// A1 range inside the sheet.
    pub range: Option<String>,
    /// Raster resolution.
    pub dpi: Option<u32>,
    /// Inclusive image count limit.
    pub max_images: u64,
    /// Inclusive pixel count limit per image.
    pub max_pixels: u64,
    /// Inclusive width/height limit per image.
    pub max_dimension: u64,
    /// Inclusive total PNG bytes limit.
    pub max_bytes: u64,
}

/// One output target (the dsh `OfficeOutputTarget`).
#[derive(Debug, Clone)]
pub struct OutputTarget {
    /// Opaque owner identity.
    pub owner: String,
    /// File name including the output extension.
    pub name: String,
}

/// One conversion request (the dsh `OfficeConversionRequest`).
#[derive(Debug, Clone)]
pub struct ConversionRequest {
    /// Input extension word.
    pub extension: String,
    /// Output format.
    pub format: String,
    /// Exact worksheet name for CSV output.
    pub sheet: Option<String>,
    /// Authorized source.
    pub source: OfficeSource,
    /// Output target.
    pub output: OutputTarget,
}

/// One recalculation request (the dsh `OfficeRecalculationRequest`).
#[derive(Debug, Clone)]
pub struct RecalculationRequest {
    /// Input extension word.
    pub extension: String,
    /// Output workbook format.
    pub format: String,
    /// Authorized source.
    pub source: OfficeSource,
    /// Output target.
    pub output: OutputTarget,
}

/// The shared Office provider over one configuration and filesystem seam.
pub struct OfficeKit {
    config: Config,
    generation: String,
    queue: Queue,
    outputs: OutputStore,
    fs: Arc<dyn FsSeam>,
}

impl std::fmt::Debug for OfficeKit {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("OfficeKit")
            .field("generation", &self.generation)
            .field("output_directory", &self.config.output_directory)
            .finish_non_exhaustive()
    }
}

/// Whether an extension is an accepted image-rendering input.
fn image_input_extension(word: &str) -> bool {
    matches!(
        word,
        "doc" | "docx" | "odt" | "xls" | "xlsx" | "ods" | "ppt" | "pptx" | "odp" | "pdf"
    )
}

/// Whether an extension is an accepted conversion input.
fn document_extension(word: &str) -> bool {
    matches!(
        word,
        "doc" | "docx" | "odt" | "xls" | "xlsx" | "ods" | "ppt" | "pptx" | "odp"
    )
}

/// Whether an extension is an accepted recalculation input.
fn workbook_extension(word: &str) -> bool {
    matches!(word, "xls" | "xlsx" | "ods")
}

impl OfficeKit {
    /// Builds the provider over one validated configuration and fs seam.
    #[must_use]
    pub fn new(config: Config, fs: Arc<dyn FsSeam>) -> Self {
        let generation = uuid::Uuid::new_v4().to_string();
        let engine = Arc::new(Engine {
            config: config.clone(),
        });
        let queue = Queue::new(config.clone(), generation.clone(), engine);
        let outputs = OutputStore::new(OutputStoreOptions {
            root: config.output_directory.clone(),
            retention_ms: config.output_retention_ms,
            max_bytes: config.max_output_store_bytes,
        });
        Self {
            config,
            generation,
            queue,
            outputs,
            fs,
        }
    }

    /// The provider generation token.
    #[must_use]
    pub fn generation(&self) -> &str {
        &self.generation
    }

    /// The absolute Host output store directory.
    #[must_use]
    pub fn output_directory(&self) -> &str {
        &self.config.output_directory
    }

    /// The provider configuration.
    #[must_use]
    pub const fn config(&self) -> &Config {
        &self.config
    }

    /// Releases the outputs of one owner (the `session/disposed` listener).
    pub fn release_owner(&self, owner: &str) {
        self.outputs.release(owner);
    }

    /// Cancels all work and deletes retained outputs (provider disposal).
    pub fn dispose(&self) {
        self.queue.dispose();
        self.outputs.dispose();
    }

    /// Converts Office bytes to PDF (the dsh `convert`).
    ///
    /// # Errors
    ///
    /// The classified failure or pass-through fs failure.
    pub fn convert(&self, request: ConvertRequest) -> Result<OfficeKitResult, WireError> {
        if !matches!(
            request.extension.as_str(),
            "doc" | "docx" | "xls" | "xlsx" | "ppt" | "pptx"
        ) {
            return Err(OfficeKitError::new(
                OfficeKitErrorCode::UnsupportedFormat,
                "The path must end in doc, docx, xls, xlsx, ppt, or pptx.",
            )
            .into());
        }
        let stored = self.queue.read(
            &QueueRequest {
                extension: request.extension,
                priority: request.priority,
                source: request.source,
                operation: OfficeOperation::Pdf,
            },
            &*self.fs,
        )?;
        match stored.output {
            OfficeOperationOutput::Pdf { pdf, missing_fonts } => Ok(OfficeKitResult {
                pdf,
                missing_fonts,
                cache_key: stored.cache_key,
                generation: stored.generation,
            }),
            _ => Err(OfficeKitError::new(
                OfficeKitErrorCode::InvalidOutput,
                "The converter produced an unexpected output.",
            )
            .into()),
        }
    }

    /// Renders selected pages/slides/worksheet areas as PNG images (the dsh
    /// `renderImages`).
    ///
    /// # Errors
    ///
    /// The classified failure or pass-through fs failure.
    pub fn render_images(
        &self,
        request: RenderImagesRequest,
    ) -> Result<OfficeImageResult, WireError> {
        if !image_input_extension(&request.extension) {
            return Err(OfficeKitError::new(
                OfficeKitErrorCode::UnsupportedFormat,
                "The path must end in doc, docx, odt, xls, xlsx, ods, ppt, pptx, odp, or pdf.",
            )
            .into());
        }
        let renderer = self.resolve_renderer(&request.extension, request.renderer)?;
        let stored = self.queue.read(
            &QueueRequest {
                extension: request.extension,
                priority: OfficeKitPriority::Foreground,
                source: request.source,
                operation: OfficeOperation::Images {
                    renderer,
                    pages: request.pages,
                    sheet: request.sheet,
                    range: request.range,
                    dpi: request.dpi,
                    max_images: request.max_images,
                    max_pixels: request.max_pixels,
                    max_dimension: request.max_dimension,
                    max_bytes: request.max_bytes,
                },
            },
            &*self.fs,
        )?;
        match stored.output {
            OfficeOperationOutput::Images {
                images,
                page_count,
                dpi,
                missing_fonts,
            } => Ok(OfficeImageResult {
                images,
                page_count,
                dpi,
                missing_fonts,
                renderer,
            }),
            _ => Err(OfficeKitError::new(
                OfficeKitErrorCode::InvalidOutput,
                "The converter produced an unexpected output.",
            )
            .into()),
        }
    }

    /// Selects the rendering backend (the dsh `resolveRenderer`).
    fn resolve_renderer(
        &self,
        extension: &str,
        requested: Option<DocumentRenderer>,
    ) -> Result<DocumentRenderer, WireError> {
        if let Some(renderer) = requested {
            if renderer == DocumentRenderer::Poppler && extension != "pdf" {
                return Err(OfficeKitError::new(
                    OfficeKitErrorCode::UnsupportedFormat,
                    "The poppler renderer accepts only pdf input.",
                )
                .into());
            }
            if let Some(error) = self.unavailable_renderer(renderer) {
                return Err(error.into());
            }
            return Ok(renderer);
        }
        let candidates: Vec<DocumentRenderer> = if extension == "pdf" {
            self.config
                .renderers
                .pdf
                .iter()
                .filter_map(|word| DocumentRenderer::parse(word))
                .collect()
        } else {
            self.config
                .renderers
                .office
                .iter()
                .filter_map(|word| DocumentRenderer::parse(word))
                .collect()
        };
        let Some(last) = candidates.last().copied() else {
            return Err(OfficeKitError::unavailable(LIBREOFFICE_UNAVAILABLE).into());
        };
        for candidate in candidates.iter().take(candidates.len().saturating_sub(1)) {
            if self.unavailable_renderer(*candidate).is_none() {
                return Ok(*candidate);
            }
        }
        Ok(last)
    }

    /// Whether a renderer cannot start on this Host.
    fn unavailable_renderer(&self, renderer: DocumentRenderer) -> Option<OfficeKitError> {
        match renderer {
            DocumentRenderer::Libreoffice => {
                Some(OfficeKitError::unavailable(LIBREOFFICE_UNAVAILABLE))
            }
            DocumentRenderer::Poppler => {
                locate_poppler(&self.config.poppler_pdftoppm, &self.config.poppler_pdfinfo).err()
            }
        }
    }

    /// Converts one document to another format and saves it in the output
    /// store (the dsh `convertTo`).
    ///
    /// # Errors
    ///
    /// The classified failure or pass-through fs failure.
    pub fn convert_to(&self, request: ConversionRequest) -> Result<OfficeFileResult, WireError> {
        if !document_extension(&request.extension) {
            return Err(OfficeKitError::new(
                OfficeKitErrorCode::UnsupportedFormat,
                "The path must end in doc, docx, odt, xls, xlsx, ods, ppt, pptx, or odp.",
            )
            .into());
        }
        let stored = self.queue.read(
            &QueueRequest {
                extension: request.extension,
                priority: OfficeKitPriority::Foreground,
                source: request.source,
                operation: OfficeOperation::Convert {
                    format: request.format,
                    sheet: request.sheet,
                },
            },
            &*self.fs,
        )?;
        self.save_file(&request.output, &stored.output)
    }

    /// Recalculates every formula of one workbook and saves it in the output
    /// store (the dsh `recalculate`).
    ///
    /// # Errors
    ///
    /// The classified failure or pass-through fs failure.
    pub fn recalculate(
        &self,
        request: RecalculationRequest,
    ) -> Result<OfficeFileResult, WireError> {
        if !workbook_extension(&request.extension) {
            return Err(OfficeKitError::new(
                OfficeKitErrorCode::UnsupportedFormat,
                "The path must end in xls, xlsx, or ods.",
            )
            .into());
        }
        let stored = self.queue.read(
            &QueueRequest {
                extension: request.extension,
                priority: OfficeKitPriority::Foreground,
                source: request.source,
                operation: OfficeOperation::Recalculate {
                    format: request.format,
                },
            },
            &*self.fs,
        )?;
        self.save_file(&request.output, &stored.output)
    }

    fn save_file(
        &self,
        output: &OutputTarget,
        result: &OfficeOperationOutput,
    ) -> Result<OfficeFileResult, WireError> {
        let OfficeOperationOutput::File {
            data,
            page_count,
            missing_fonts,
        } = result
        else {
            return Err(OfficeKitError::new(
                OfficeKitErrorCode::InvalidOutput,
                "The converter produced an unexpected output.",
            )
            .into());
        };
        let path = self
            .outputs
            .save(&output.owner, &output.name, data)
            .map_err(|error| WireError::from_office(&error))?;
        Ok(OfficeFileResult {
            path,
            bytes: u64::try_from(data.len()).unwrap_or(u64::MAX),
            page_count: *page_count,
            missing_fonts: missing_fonts.clone(),
        })
    }

    /// Inspects installed `LibreOffice` Kit runtime metadata (the dsh
    /// `discoverRuntime`): `None` because no Kit is installed.
    #[must_use]
    pub const fn discover_runtime(&self) -> Option<Value> {
        None
    }

    /// Opens an interactive native document (the dsh `openDocument`): no
    /// interactive editor exists in this distribution.
    ///
    /// # Errors
    ///
    /// `unavailable` always.
    pub fn open_document(&self) -> Result<Value, WireError> {
        Err(OfficeKitError::unavailable(LIBREOFFICE_EDITOR_UNAVAILABLE).into())
    }

    /// Renders one Office file to PDF for preview (the dsh `@Remote render`):
    /// the caller has authorized the path; the kit re-reads it through its
    /// fs seam and refuses a changed source.
    ///
    /// # Errors
    ///
    /// The classified failure or pass-through fs failure.
    pub fn render_preview(
        &self,
        path: &str,
        priority: OfficeKitPriority,
        version: Option<&str>,
        bytes: Option<u64>,
    ) -> Result<Value, WireError> {
        let bytes_slice = path.as_bytes();
        let drive_absolute = bytes_slice.first().is_some_and(u8::is_ascii_alphabetic)
            && bytes_slice.get(1) == Some(&b':')
            && bytes_slice
                .get(2)
                .is_some_and(|byte| *byte == b'/' || *byte == b'\\');
        if path.contains('\0')
            || !(path.starts_with('/') || path.starts_with("\\\\") || drive_absolute)
        {
            return Err(WireError::office(&OfficeKitError::invalid_request(
                "Office path must be absolute.",
            )));
        }
        let extension = path
            .rsplit('.')
            .next()
            .unwrap_or_default()
            .to_ascii_lowercase();
        if OfficeExtension::parse(&extension).is_none() {
            return Err(OfficeKitError::new(
                OfficeKitErrorCode::UnsupportedFormat,
                "The path must end in doc, docx, xls, xlsx, ppt, or pptx.",
            )
            .into());
        }
        let source = if let Some(version) = version {
            OfficeSource {
                key: format!("preview:{path}"),
                version: version.to_owned(),
                bytes,
                path: path.to_owned(),
                cwd: None,
            }
        } else {
            let target = self
                .fs
                .resolve(path, None)
                .map_err(|failure| WireError::fs(failure.code, failure.message))?;
            let info = self
                .fs
                .stat(&target)
                .map_err(|failure| WireError::fs(failure.code, failure.message))?;
            let Some(info) = info.filter(|info| info.kind == "file") else {
                return Err(OfficeKitError::source_changed("The source changed.").into());
            };
            OfficeSource {
                key: format!("preview:{path}"),
                version: info.version,
                bytes: info.size,
                path: path.to_owned(),
                cwd: None,
            }
        };
        let resolved_version = source.version.clone();
        let result = self.convert(ConvertRequest {
            extension,
            priority,
            source,
        })?;
        Ok(json!({
            "ok": true,
            "absolutePath": path,
            "version": resolved_version,
            "bytes": result.pdf.len(),
            "data": fr_wire::base64::encode_base64(&result.pdf),
            "missingFonts": result.missing_fonts,
            "generation": result.generation,
        }))
    }
}
