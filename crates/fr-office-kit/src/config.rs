// Rust guideline compliant 2026-12-30
//! The `fr-office-kit` row configuration (dsh `office-kit/src/index.ts`
//! Config 1:1, keys projected to kebab-case).

use std::path::{Path, PathBuf};

use serde_json::Value;

/// The default conversion concurrency.
pub const DEFAULT_MAX_CONCURRENT_CONVERSIONS: u64 = 2;
/// The default queued job limit.
pub const DEFAULT_MAX_QUEUED_JOBS: u64 = 8;
/// The default outstanding reader limit.
pub const DEFAULT_MAX_READERS: u64 = 32;
/// The default reserved source byte limit.
pub const DEFAULT_MAX_SOURCE_BYTES: u64 = 104_857_600;
/// The default background conversion limit.
pub const DEFAULT_MAX_BACKGROUND_CONVERSIONS: u64 = 1;
/// The default retained output entry count.
pub const DEFAULT_MAX_CACHED_ENTRIES: u64 = 8;
/// The default retained output byte limit.
pub const DEFAULT_MAX_CACHED_BYTES: u64 = 134_217_728;
/// The default retained source alias count.
pub const DEFAULT_MAX_SOURCE_ENTRIES: u64 = 64;
/// The default output retention window (24 hours).
pub const DEFAULT_OUTPUT_RETENTION_MS: u64 = 86_400_000;
/// The default output store byte limit (512 MiB).
pub const DEFAULT_MAX_OUTPUT_STORE_BYTES: u64 = 536_870_912;
/// The default conversion deadline.
pub const DEFAULT_TIMEOUT_MS: u64 = 60_000;
/// The default input byte limit (50 MiB).
pub const DEFAULT_MAX_INPUT_BYTES: u64 = 52_428_800;
/// The default output byte limit (100 MiB).
pub const DEFAULT_MAX_OUTPUT_BYTES: u64 = 104_857_600;
/// The default PDF image resolution.
pub const DEFAULT_MAX_IMAGE_RESOLUTION: u64 = 192;
/// The default OOXML archive entry limit.
pub const DEFAULT_MAX_ARCHIVE_ENTRIES: u64 = 10_000;
/// The default OOXML uncompressed byte limit (250 MiB).
pub const DEFAULT_MAX_UNCOMPRESSED_BYTES: u64 = 262_144_000;
/// The default font file count limit.
pub const DEFAULT_MAX_FONT_FILES: u64 = 20_000;
/// The default single font file byte limit (256 MiB).
pub const DEFAULT_MAX_FONT_FILE_BYTES: u64 = 268_435_456;
/// The default loaded font byte limit (512 MiB).
pub const DEFAULT_MAX_LOADED_FONT_BYTES: u64 = 536_870_912;

/// The renderer order per input type (dsh `renderers`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Renderers {
    /// Order for every input except PDF; excludes `poppler`.
    pub office: Vec<String>,
    /// Order for PDF input.
    pub pdf: Vec<String>,
}

impl Default for Renderers {
    fn default() -> Self {
        Self {
            office: vec!["libreoffice".to_owned()],
            pdf: vec!["poppler".to_owned(), "libreoffice".to_owned()],
        }
    }
}

/// The validated provider configuration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Config {
    /// Maximum simultaneous conversions.
    pub max_concurrent_conversions: u64,
    /// Maximum queued metadata-only jobs.
    pub max_queued_jobs: u64,
    /// Maximum outstanding readers.
    pub max_readers: u64,
    /// Maximum reserved bytes across admitted source reads.
    pub max_source_bytes: u64,
    /// Maximum concurrent background jobs.
    pub max_background_conversions: u64,
    /// Maximum retained content-addressed outputs.
    pub max_cached_entries: u64,
    /// Maximum retained output bytes.
    pub max_cached_bytes: u64,
    /// Maximum retained source-version aliases.
    pub max_source_entries: u64,
    /// Absolute directory for converted and recalculated files.
    pub output_directory: String,
    /// Milliseconds a converted or recalculated file is kept.
    pub output_retention_ms: u64,
    /// Maximum bytes across retained converted and recalculated files.
    pub max_output_store_bytes: u64,
    /// Conversion deadline in milliseconds.
    pub timeout_ms: u64,
    /// Maximum authorized source bytes.
    pub max_input_bytes: u64,
    /// Maximum complete PDF, converted, or recalculated file bytes.
    pub max_output_bytes: u64,
    /// Image resolution in DPI of PDF exports.
    pub max_image_resolution: u64,
    /// Maximum OOXML ZIP entries.
    pub max_archive_entries: u64,
    /// Maximum total declared uncompressed OOXML bytes.
    pub max_uncompressed_bytes: u64,
    /// Absolute font roots.
    pub font_directories: Option<Vec<String>>,
    /// Ordered font-family preference groups.
    pub font_fallbacks: Option<Vec<Vec<String>>>,
    /// Maximum physical font files indexed by each converter.
    pub max_font_files: u64,
    /// Maximum individual font-file bytes.
    pub max_font_file_bytes: u64,
    /// Maximum original font bytes loaded for a conversion.
    pub max_loaded_font_bytes: u64,
    /// Image rendering backend order.
    pub renderers: Renderers,
    /// `pdftoppm` executable.
    pub poppler_pdftoppm: String,
    /// `pdfinfo` executable.
    pub poppler_pdfinfo: String,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            max_concurrent_conversions: DEFAULT_MAX_CONCURRENT_CONVERSIONS,
            max_queued_jobs: DEFAULT_MAX_QUEUED_JOBS,
            max_readers: DEFAULT_MAX_READERS,
            max_source_bytes: DEFAULT_MAX_SOURCE_BYTES,
            max_background_conversions: DEFAULT_MAX_BACKGROUND_CONVERSIONS,
            max_cached_entries: DEFAULT_MAX_CACHED_ENTRIES,
            max_cached_bytes: DEFAULT_MAX_CACHED_BYTES,
            max_source_entries: DEFAULT_MAX_SOURCE_ENTRIES,
            output_directory: String::new(),
            output_retention_ms: DEFAULT_OUTPUT_RETENTION_MS,
            max_output_store_bytes: DEFAULT_MAX_OUTPUT_STORE_BYTES,
            timeout_ms: DEFAULT_TIMEOUT_MS,
            max_input_bytes: DEFAULT_MAX_INPUT_BYTES,
            max_output_bytes: DEFAULT_MAX_OUTPUT_BYTES,
            max_image_resolution: DEFAULT_MAX_IMAGE_RESOLUTION,
            max_archive_entries: DEFAULT_MAX_ARCHIVE_ENTRIES,
            max_uncompressed_bytes: DEFAULT_MAX_UNCOMPRESSED_BYTES,
            font_directories: None,
            font_fallbacks: None,
            max_font_files: DEFAULT_MAX_FONT_FILES,
            max_font_file_bytes: DEFAULT_MAX_FONT_FILE_BYTES,
            max_loaded_font_bytes: DEFAULT_MAX_LOADED_FONT_BYTES,
            renderers: Renderers::default(),
            poppler_pdftoppm: "pdftoppm".to_owned(),
            poppler_pdfinfo: "pdfinfo".to_owned(),
        }
    }
}

fn integer(
    value: Option<&Value>,
    key: &str,
    default: u64,
    min: u64,
    max: u64,
) -> Result<u64, String> {
    match value {
        None | Some(Value::Null) => Ok(default),
        Some(Value::Number(number)) => {
            let Some(value) = number.as_u64() else {
                return Err(format!("office-kit: {key} must be a non-negative integer"));
            };
            if value < min || value > max {
                return Err(format!("office-kit: {key} must be between {min} and {max}"));
            }
            Ok(value)
        }
        Some(_) => Err(format!("office-kit: {key} must be a non-negative integer")),
    }
}

fn nonempty_string(value: Option<&Value>, key: &str) -> Result<Option<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(None),
        Some(Value::String(text)) if !text.is_empty() => Ok(Some(text.clone())),
        Some(Value::String(_)) => Err(format!("office-kit: {key} must be a non-empty string")),
        Some(_) => Err(format!("office-kit: {key} must be a string")),
    }
}

fn renderer_list(
    value: Option<&Value>,
    key: &str,
    default: &[&str],
) -> Result<Vec<String>, String> {
    match value {
        None | Some(Value::Null) => Ok(default.iter().map(|word| (*word).to_owned()).collect()),
        Some(Value::Array(items)) => {
            if items.is_empty() {
                return Err(format!("office-kit: {key} must not be empty"));
            }
            let mut list = Vec::with_capacity(items.len());
            for item in items {
                let Some(word) = item.as_str() else {
                    return Err(format!("office-kit: {key} entries must be renderer words"));
                };
                if word != "libreoffice" && word != "poppler" {
                    return Err(format!(
                        "office-kit: {key} entries must be libreoffice or poppler"
                    ));
                }
                if list.iter().any(|existing| existing == word) {
                    return Err(format!("office-kit: {key} must not repeat a renderer"));
                }
                list.push(word.to_owned());
            }
            Ok(list)
        }
        Some(_) => Err(format!("office-kit: {key} must be an array")),
    }
}

/// Resolves the default output directory (`<FR_HOME>/office-kit/outputs`).
///
/// # Errors
///
/// The home resolution failure.
pub fn default_output_directory() -> Result<String, String> {
    let home = fr_config::resolve_home(None)
        .map_err(|error| format!("office-kit: cannot resolve FR_HOME: {error}"))?;
    Ok(home
        .join("office-kit")
        .join("outputs")
        .display()
        .to_string())
}

struct AdmissionLimits {
    concurrent_conversions: u64,
    queued_jobs: u64,
    readers: u64,
    source_bytes: u64,
    background_conversions: u64,
    cached_entries: u64,
    cached_bytes: u64,
    source_entries: u64,
}

struct OutputLimits {
    output_directory: String,
    retention_ms: u64,
    store_bytes: u64,
    timeout_ms: u64,
    input_bytes: u64,
    output_bytes: u64,
    image_resolution: u64,
    archive_entries: u64,
    uncompressed_bytes: u64,
}

struct FontLists {
    directories: Option<Vec<String>>,
    fallbacks: Option<Vec<Vec<String>>>,
}

struct FontSettings {
    directories: Option<Vec<String>>,
    fallbacks: Option<Vec<Vec<String>>>,
    files: u64,
    file_bytes: u64,
    loaded_bytes: u64,
}

fn resolve_admission(config: &Value, max: u64) -> Result<AdmissionLimits, String> {
    Ok(AdmissionLimits {
        concurrent_conversions: integer(
            config.get("max-concurrent-conversions"),
            "max-concurrent-conversions",
            DEFAULT_MAX_CONCURRENT_CONVERSIONS,
            1,
            max,
        )?,
        queued_jobs: integer(
            config.get("max-queued-jobs"),
            "max-queued-jobs",
            DEFAULT_MAX_QUEUED_JOBS,
            1,
            max,
        )?,
        readers: integer(
            config.get("max-readers"),
            "max-readers",
            DEFAULT_MAX_READERS,
            1,
            max,
        )?,
        source_bytes: integer(
            config.get("max-source-bytes"),
            "max-source-bytes",
            DEFAULT_MAX_SOURCE_BYTES,
            1,
            max,
        )?,
        background_conversions: integer(
            config.get("max-background-conversions"),
            "max-background-conversions",
            DEFAULT_MAX_BACKGROUND_CONVERSIONS,
            0,
            max,
        )?,
        cached_entries: integer(
            config.get("max-cached-entries"),
            "max-cached-entries",
            DEFAULT_MAX_CACHED_ENTRIES,
            1,
            max,
        )?,
        cached_bytes: integer(
            config.get("max-cached-bytes"),
            "max-cached-bytes",
            DEFAULT_MAX_CACHED_BYTES,
            1,
            max,
        )?,
        source_entries: integer(
            config.get("max-source-entries"),
            "max-source-entries",
            DEFAULT_MAX_SOURCE_ENTRIES,
            1,
            max,
        )?,
    })
}

fn resolve_output_limits(config: &Value, max: u64) -> Result<OutputLimits, String> {
    let output_directory =
        match nonempty_string(config.get("output-directory"), "output-directory")? {
            Some(path) => path,
            None => default_output_directory()?,
        };
    Ok(OutputLimits {
        output_directory,
        retention_ms: integer(
            config.get("output-retention-ms"),
            "output-retention-ms",
            DEFAULT_OUTPUT_RETENTION_MS,
            1,
            2_147_483_647,
        )?,
        store_bytes: integer(
            config.get("max-output-store-bytes"),
            "max-output-store-bytes",
            DEFAULT_MAX_OUTPUT_STORE_BYTES,
            1,
            max,
        )?,
        timeout_ms: integer(
            config.get("timeout-ms"),
            "timeout-ms",
            DEFAULT_TIMEOUT_MS,
            1,
            2_147_483_647,
        )?,
        input_bytes: integer(
            config.get("max-input-bytes"),
            "max-input-bytes",
            DEFAULT_MAX_INPUT_BYTES,
            1,
            max - 1,
        )?,
        output_bytes: integer(
            config.get("max-output-bytes"),
            "max-output-bytes",
            DEFAULT_MAX_OUTPUT_BYTES,
            1,
            max - 1,
        )?,
        image_resolution: integer(
            config.get("max-image-resolution"),
            "max-image-resolution",
            DEFAULT_MAX_IMAGE_RESOLUTION,
            1,
            2_147_483_647,
        )?,
        archive_entries: integer(
            config.get("max-archive-entries"),
            "max-archive-entries",
            DEFAULT_MAX_ARCHIVE_ENTRIES,
            1,
            max,
        )?,
        uncompressed_bytes: integer(
            config.get("max-uncompressed-bytes"),
            "max-uncompressed-bytes",
            DEFAULT_MAX_UNCOMPRESSED_BYTES,
            1,
            max,
        )?,
    })
}

fn resolve_font_lists(config: &Value) -> Result<FontLists, String> {
    let font_directories = match config.get("font-directories") {
        None | Some(Value::Null) => None,
        Some(Value::Array(items)) => {
            let mut directories = Vec::with_capacity(items.len());
            for item in items {
                let Some(path) = item.as_str().filter(|path| !path.is_empty()) else {
                    return Err(
                        "office-kit: font-directories entries must be non-empty strings".to_owned(),
                    );
                };
                if !Path::new(path).is_absolute() {
                    return Err("fontDirectories must contain absolute paths.".to_owned());
                }
                directories.push(path.to_owned());
            }
            Some(directories)
        }
        Some(_) => return Err("office-kit: font-directories must be an array".to_owned()),
    };
    let font_fallbacks = match config.get("font-fallbacks") {
        None | Some(Value::Null) => None,
        Some(Value::Array(groups)) => {
            let mut fallbacks = Vec::with_capacity(groups.len());
            for group in groups {
                let Some(items) = group.as_array() else {
                    return Err("office-kit: font-fallbacks entries must be arrays".to_owned());
                };
                if items.len() < 2 {
                    return Err(
                        "office-kit: font-fallbacks groups need at least two names".to_owned()
                    );
                }
                let mut names = Vec::with_capacity(items.len());
                for item in items {
                    let Some(name) = item
                        .as_str()
                        .filter(|name| name.chars().any(|ch| !ch.is_whitespace()))
                    else {
                        return Err("office-kit: font-fallbacks names must contain non-whitespace characters".to_owned());
                    };
                    names.push(name.to_owned());
                }
                fallbacks.push(names);
            }
            Some(fallbacks)
        }
        Some(_) => return Err("office-kit: font-fallbacks must be an array".to_owned()),
    };
    Ok(FontLists {
        directories: font_directories,
        fallbacks: font_fallbacks,
    })
}

fn resolve_font_settings(config: &Value, max: u64) -> Result<FontSettings, String> {
    let lists = resolve_font_lists(config)?;
    Ok(FontSettings {
        directories: lists.directories,
        fallbacks: lists.fallbacks,
        files: integer(
            config.get("max-font-files"),
            "max-font-files",
            DEFAULT_MAX_FONT_FILES,
            1,
            max,
        )?,
        file_bytes: integer(
            config.get("max-font-file-bytes"),
            "max-font-file-bytes",
            DEFAULT_MAX_FONT_FILE_BYTES,
            1,
            max,
        )?,
        loaded_bytes: integer(
            config.get("max-loaded-font-bytes"),
            "max-loaded-font-bytes",
            DEFAULT_MAX_LOADED_FONT_BYTES,
            1,
            max,
        )?,
    })
}

fn resolve_renderers(config: &Value) -> Result<Renderers, String> {
    let renderers = match config.get("renderers") {
        None | Some(Value::Null) => Renderers::default(),
        Some(Value::Object(object)) => Renderers {
            office: renderer_list(object.get("office"), "renderers.office", &["libreoffice"])?,
            pdf: renderer_list(
                object.get("pdf"),
                "renderers.pdf",
                &["poppler", "libreoffice"],
            )?,
        },
        Some(_) => return Err("office-kit: renderers must be an object".to_owned()),
    };
    if renderers.office.iter().any(|word| word == "poppler") {
        return Err(
            "renderers.office must not include poppler, which renders only pdf.".to_owned(),
        );
    }
    Ok(renderers)
}

fn resolve_poppler(config: &Value) -> Result<(String, String), String> {
    let mut pdftoppm = "pdftoppm".to_owned();
    let mut pdfinfo = "pdfinfo".to_owned();
    if let Some(poppler) = config.get("poppler") {
        let object = poppler
            .as_object()
            .ok_or_else(|| "office-kit: poppler must be an object".to_owned())?;
        if let Some(value) = nonempty_string(object.get("pdftoppm"), "poppler.pdftoppm")? {
            pdftoppm = value;
        }
        if let Some(value) = nonempty_string(object.get("pdfinfo"), "poppler.pdfinfo")? {
            pdfinfo = value;
        }
    }
    Ok((pdftoppm, pdfinfo))
}

/// Parses and validates one row configuration (dsh `Config`).
///
/// # Errors
///
/// The dsh validation texts.
pub fn resolve_config(config: &Value) -> Result<Config, String> {
    let max = u64::MAX;
    let admission = resolve_admission(config, max)?;
    let output = resolve_output_limits(config, max)?;
    let fonts = resolve_font_settings(config, max)?;
    let renderers = resolve_renderers(config)?;
    let (poppler_pdftoppm, poppler_pdfinfo) = resolve_poppler(config)?;
    let resolved = Config {
        max_concurrent_conversions: admission.concurrent_conversions,
        max_queued_jobs: admission.queued_jobs,
        max_readers: admission.readers,
        max_source_bytes: admission.source_bytes,
        max_background_conversions: admission.background_conversions,
        max_cached_entries: admission.cached_entries,
        max_cached_bytes: admission.cached_bytes,
        max_source_entries: admission.source_entries,
        output_directory: output.output_directory,
        output_retention_ms: output.retention_ms,
        max_output_store_bytes: output.store_bytes,
        timeout_ms: output.timeout_ms,
        max_input_bytes: output.input_bytes,
        max_output_bytes: output.output_bytes,
        max_image_resolution: output.image_resolution,
        max_archive_entries: output.archive_entries,
        max_uncompressed_bytes: output.uncompressed_bytes,
        font_directories: fonts.directories,
        font_fallbacks: fonts.fallbacks,
        max_font_files: fonts.files,
        max_font_file_bytes: fonts.file_bytes,
        max_loaded_font_bytes: fonts.loaded_bytes,
        renderers,
        poppler_pdftoppm,
        poppler_pdfinfo,
    };
    if resolved.max_source_bytes < resolved.max_input_bytes {
        return Err("maxSourceBytes must be at least maxInputBytes.".to_owned());
    }
    if !Path::new(&resolved.output_directory).is_absolute() {
        return Err("outputDirectory must be an absolute path.".to_owned());
    }
    Ok(resolved)
}

/// The configured output directory as a path.
#[must_use]
pub fn output_path(config: &Config) -> PathBuf {
    PathBuf::from(&config.output_directory)
}
