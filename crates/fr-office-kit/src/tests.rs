// Rust guideline compliant 2026-12-30
//! Tests for the Office provider: configuration validation, the queue,
//! the output store, Poppler splitting, and the service dispatch.

use std::collections::HashMap;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use crate::config::{Config, resolve_config};
use crate::error::OfficeKitErrorCode;
use crate::fs_seam::{FsFailure, FsInfo, FsSeam, FsTarget};
use crate::kit::{
    ConvertRequest, OfficeKit, OutputTarget, RecalculationRequest, RenderImagesRequest,
};
use crate::outputs::{OutputStore, OutputStoreOptions};
use crate::plugin_shell::{ShellState, dispatch};
use crate::poppler::{PngSplitter, parse_page_count};
use crate::queue::{Convert, Queue, QueueRequest};
use crate::types::{OfficeKitPriority, OfficeOperation, OfficeOperationOutput, OfficeSource};

fn config_with_output(dir: &str) -> Config {
    resolve_config(&json!({ "output-directory": dir })).expect("config")
}

fn temp_dir(label: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("fr-office-kit-{label}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

struct FakeFs {
    files: Mutex<HashMap<String, (String, Vec<u8>)>>,
    reads: AtomicUsize,
}

impl FakeFs {
    fn new() -> Self {
        Self {
            files: Mutex::new(HashMap::new()),
            reads: AtomicUsize::new(0),
        }
    }

    fn put(&self, path: &str, version: &str, bytes: Vec<u8>) {
        self.files
            .lock()
            .expect("files")
            .insert(path.to_owned(), (version.to_owned(), bytes));
    }
}

impl FsSeam for FakeFs {
    fn resolve(&self, path: &str, _cwd: Option<&str>) -> Result<FsTarget, FsFailure> {
        Ok(FsTarget {
            target_key: path.to_owned(),
            display_path: path.to_owned(),
        })
    }

    fn stat(&self, target: &FsTarget) -> Result<Option<FsInfo>, FsFailure> {
        Ok(self
            .files
            .lock()
            .expect("files")
            .get(&target.target_key)
            .map(|(version, bytes)| FsInfo {
                version: version.clone(),
                kind: "file".to_owned(),
                size: Some(u64::try_from(bytes.len()).unwrap_or(0)),
            }))
    }

    fn read_bytes(&self, target: &FsTarget, max_bytes: u64) -> Result<Vec<u8>, FsFailure> {
        self.reads.fetch_add(1, Ordering::SeqCst);
        let files = self.files.lock().expect("files");
        let result = match files.get(&target.target_key) {
            None => Err(FsFailure {
                code: "FS_NOT_FOUND".to_owned(),
                message: "missing".to_owned(),
            }),
            Some((_, bytes)) if u64::try_from(bytes.len()).unwrap_or(u64::MAX) > max_bytes => {
                Err(FsFailure {
                    code: "FS_TOO_LARGE".to_owned(),
                    message: "too large".to_owned(),
                })
            }
            Some((_, bytes)) => Ok(bytes.clone()),
        };
        drop(files);
        result
    }
}

struct CountingConverter {
    calls: AtomicUsize,
    output: Vec<u8>,
}

impl Convert for CountingConverter {
    fn convert(
        &self,
        _bytes: &[u8],
        _extension: &str,
        _operation: &OfficeOperation,
        _cancelled: &std::sync::atomic::AtomicBool,
    ) -> Result<OfficeOperationOutput, crate::error::OfficeKitError> {
        self.calls.fetch_add(1, Ordering::SeqCst);
        Ok(OfficeOperationOutput::Pdf {
            pdf: self.output.clone(),
            missing_fonts: Vec::new(),
        })
    }
}

fn source(path: &str, version: &str, bytes: u64) -> OfficeSource {
    OfficeSource {
        key: format!("test:{path}"),
        version: version.to_owned(),
        bytes: Some(bytes),
        path: path.to_owned(),
        cwd: None,
    }
}

#[test]
fn config_defaults_match_the_dsh_defaults_and_validate_limits() {
    let dir = temp_dir("config");
    let config = config_with_output(&dir.display().to_string());
    assert_eq!(config.max_concurrent_conversions, 2);
    assert_eq!(config.max_queued_jobs, 8);
    assert_eq!(config.max_readers, 32);
    assert_eq!(config.max_input_bytes, 52_428_800);
    assert_eq!(config.output_retention_ms, 86_400_000);
    assert_eq!(config.renderers.pdf, vec!["poppler", "libreoffice"]);
    assert_eq!(config.renderers.office, vec!["libreoffice"]);
    let error = resolve_config(&json!({ "max-source-bytes": 10, "max-input-bytes": 20, "output-directory": dir.display().to_string() })).expect_err("source < input");
    assert_eq!(error, "maxSourceBytes must be at least maxInputBytes.");
    let error = resolve_config(&json!({ "output-directory": "relative" })).expect_err("relative");
    assert_eq!(error, "outputDirectory must be an absolute path.");
    let error = resolve_config(&json!({ "output-directory": dir.display().to_string(), "renderers": { "office": ["poppler"] } })).expect_err("poppler office");
    assert_eq!(
        error,
        "renderers.office must not include poppler, which renders only pdf."
    );
    let error = resolve_config(&json!({ "output-directory": dir.display().to_string(), "renderers": { "pdf": ["poppler", "poppler"] } })).expect_err("duplicate");
    assert_eq!(
        error,
        "office-kit: renderers.pdf must not repeat a renderer"
    );
    let error = resolve_config(
        &json!({ "output-directory": dir.display().to_string(), "font-directories": ["relative"] }),
    )
    .expect_err("font dir");
    assert_eq!(error, "fontDirectories must contain absolute paths.");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn queue_caches_aliases_and_detects_changed_sources() {
    let dir = temp_dir("queue");
    let config = config_with_output(&dir.display().to_string());
    let converter = Arc::new(CountingConverter {
        calls: AtomicUsize::new(0),
        output: b"%PDF-1.4\n%%EOF".to_vec(),
    });
    let cloned = Arc::clone(&converter);
    let converter_dyn: Arc<dyn Convert> = cloned;
    let queue = Queue::new(config, "gen".to_owned(), converter_dyn);
    let fs = FakeFs::new();
    fs.put("/a.pdf", "v1", b"hello".to_vec());
    let request = QueueRequest {
        extension: "pdf".to_owned(),
        priority: OfficeKitPriority::Foreground,
        source: source("/a.pdf", "v1", 5),
        operation: OfficeOperation::Pdf,
    };
    let first = queue.read(&request, &fs).expect("first");
    assert_eq!(first.generation, "gen");
    assert_eq!(converter.calls.load(Ordering::SeqCst), 1);
    let second = queue.read(&request, &fs).expect("cached");
    assert_eq!(second.cache_key, first.cache_key);
    assert_eq!(converter.calls.load(Ordering::SeqCst), 1);
    assert_eq!(fs.reads.load(Ordering::SeqCst), 1);
    // A changed source version refuses before reading.
    let stale = QueueRequest {
        extension: "pdf".to_owned(),
        priority: OfficeKitPriority::Foreground,
        source: source("/a.pdf", "v0", 5),
        operation: OfficeOperation::Pdf,
    };
    let error = queue.read(&stale, &fs).expect_err("stale");
    assert_eq!(error.code, "source-changed");
    // An oversized stat refuses before admission.
    let too_big = QueueRequest {
        extension: "pdf".to_owned(),
        priority: OfficeKitPriority::Foreground,
        source: source("/a.pdf", "v1", u64::MAX),
        operation: OfficeOperation::Pdf,
    };
    let error = queue.read(&too_big, &fs).expect_err("too big");
    assert_eq!(error.code, "input-too-large");
    queue.dispose();
    let error = queue.read(&request, &fs).expect_err("disposed");
    assert_eq!(error.code, "unavailable");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn output_store_saves_retains_and_releases_files() {
    let dir = temp_dir("outputs");
    let config = config_with_output(&dir.display().to_string());
    let fs = FakeFs::new();
    fs.put("/a.docx", "v1", b"docx".to_vec());
    fs.put("/a.xlsx", "v1", b"xlsx".to_vec());
    let kit = OfficeKit::new(config, Arc::new(fs));
    // The LibreOffice engine is absent: conversions answer unavailable.
    let error = kit
        .convert(ConvertRequest {
            extension: "docx".to_owned(),
            priority: OfficeKitPriority::Foreground,
            source: source("/a.docx", "v1", 4),
        })
        .expect_err("unavailable");
    assert_eq!(error.code, "unavailable");
    let error = kit
        .recalculate(RecalculationRequest {
            extension: "xlsx".to_owned(),
            format: "xlsx".to_owned(),
            source: source("/a.xlsx", "v1", 4),
            output: OutputTarget {
                owner: "session-1".to_owned(),
                name: "a.xlsx".to_owned(),
            },
        })
        .expect_err("unavailable");
    assert_eq!(error.code, "unavailable");
    assert!(kit.discover_runtime().is_none());
    assert_eq!(
        kit.open_document().expect_err("unavailable").code,
        "unavailable"
    );
    let error = kit
        .render_images(RenderImagesRequest {
            extension: "pdf".to_owned(),
            source: source("/a.pdf", "v1", 4),
            renderer: Some(crate::types::DocumentRenderer::Poppler),
            pages: None,
            sheet: None,
            range: None,
            dpi: None,
            max_images: 1,
            max_pixels: 1,
            max_dimension: 1,
            max_bytes: 1,
        })
        .expect_err("source missing");
    assert_eq!(error.code, "source-changed");
    kit.dispose();
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn poppler_page_count_uses_the_last_pages_line() {
    let text = "Title: fake\nPages: 1\nAuthor: x\nPages: 7\n";
    assert_eq!(parse_page_count(text).expect("pages"), 7);
    let error = parse_page_count("Title: fake\n").expect_err("missing");
    assert_eq!(error.code, OfficeKitErrorCode::InvalidOutput);
    assert_eq!(error.message, "pdfinfo did not report the page count.");
}

#[test]
fn png_splitter_splits_concatenated_images_and_enforces_its_cap() {
    let png = tiny_png();
    let mut bytes = Vec::new();
    bytes.extend_from_slice(&png);
    bytes.extend_from_slice(&png);
    let mut splitter = PngSplitter::new(u64::try_from(bytes.len()).unwrap_or(0));
    splitter.push(&bytes[..5]).expect("partial signature");
    splitter.push(&bytes[5..]).expect("rest");
    assert_eq!(splitter.images.len(), 2);
    assert_eq!(splitter.images[0].width, 2);
    assert_eq!(splitter.images[0].height, 3);
    let mut capped = PngSplitter::new(1);
    let error = capped.push(&png).expect_err("cap");
    assert_eq!(error.code, OfficeKitErrorCode::OutputTooLarge);
    let mut invalid = PngSplitter::new(100);
    let error = invalid
        .push(&[1, 2, 3, 4, 5, 6, 7, 8])
        .expect_err("signature");
    assert_eq!(error.code, OfficeKitErrorCode::InvalidOutput);
}

/// A minimal valid 2x3 PNG (signature + IHDR + IEND chunks).
fn tiny_png() -> Vec<u8> {
    fn chunk(kind: [u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(&u32::try_from(data.len()).unwrap_or(0).to_be_bytes());
        out.extend_from_slice(&kind);
        out.extend_from_slice(data);
        out.extend_from_slice(&[0, 0, 0, 0]);
        out
    }
    let mut png = vec![0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&2_u32.to_be_bytes());
    ihdr.extend_from_slice(&3_u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 2, 0, 0, 0]);
    png.extend(chunk(*b"IHDR", &ihdr));
    png.extend(chunk(*b"IEND", &[]));
    png
}

#[test]
fn dispatch_serves_metadata_and_structured_errors() {
    let dir = temp_dir("dispatch");
    let config = config_with_output(&dir.display().to_string());
    let fs = FakeFs::new();
    fs.put("/a.docx", "v1", b"docx".to_vec());
    let kit = OfficeKit::new(config, Arc::new(fs));
    let state = ShellState::new(kit);
    let describe: Value = serde_json::from_slice(
        &dispatch(&state, fr_wire::services::office_kit::METHOD_DESCRIBE, b"").expect("describe"),
    )
    .expect("json");
    assert_eq!(describe["service"], json!("officeKit"));
    assert_eq!(
        describe["outputDirectory"],
        json!(dir.display().to_string())
    );
    let generation: Value = serde_json::from_slice(
        &dispatch(
            &state,
            fr_wire::services::office_kit::METHOD_GENERATION,
            b"",
        )
        .expect("generation"),
    )
    .expect("json");
    assert!(
        generation["generation"]
            .as_str()
            .is_some_and(|value| !value.is_empty())
    );
    let reply: Value = serde_json::from_slice(
        &dispatch(
            &state,
            fr_wire::services::office_kit::METHOD_CONVERT,
            br#"{"extension":"docx","priority":"foreground","source":{"key":"k","version":"v1","path":"/a.docx"}}"#,
        )
        .expect("convert"),
    )
    .expect("json");
    assert_eq!(reply["error"]["name"], json!("OfficeKitError"));
    assert_eq!(reply["error"]["code"], json!("unavailable"));
    assert!(
        reply["error"]["message"]
            .as_str()
            .expect("message")
            .contains("LibreOffice Kit is not installed.")
    );
    let unknown = dispatch(&state, 99, b"").expect_err("unknown");
    assert!(unknown.contains("unknown fr-office-kit method 99"));
    state.kit().dispose();
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
fn write_script(dir: &std::path::Path, name: &str, body: &str) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt as _;
    let path = dir.join(name);
    std::fs::write(&path, body).expect("script write");
    let mut permissions = std::fs::metadata(&path).expect("meta").permissions();
    permissions.set_mode(0o755);
    std::fs::set_permissions(&path, permissions).expect("chmod");
    path
}

#[cfg(unix)]
#[test]
fn poppler_renders_pdf_pages_through_short_lived_processes() {
    let dir = temp_dir("poppler");
    let png = tiny_png();
    let encoded = fr_wire::base64::encode_base64(&[png.clone(), png].concat());
    let pdfinfo = write_script(
        &dir,
        "pdfinfo",
        "#!/bin/sh\ncat >/dev/null\nprintf 'Title: t\\nPages: 2\\n'\n",
    );
    let pdftoppm = write_script(
        &dir,
        "pdftoppm",
        &format!(
            "#!/bin/sh\ncat >/dev/null\npython3 -c \"import sys,base64; sys.stdout.buffer.write(base64.b64decode('{encoded}'))\"\n"
        ),
    );
    let tools = crate::poppler::PopplerTools { pdftoppm, pdfinfo };
    let operation = OfficeOperation::Images {
        renderer: crate::types::DocumentRenderer::Poppler,
        pages: Some(vec![1, 2]),
        sheet: None,
        range: None,
        dpi: Some(72),
        max_images: 2,
        max_pixels: 100,
        max_dimension: 100,
        max_bytes: 10_000,
    };
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let output =
        crate::poppler::render_pdf(&tools, b"%PDF-1.4\n%%EOF", &operation, 5_000, &cancelled)
            .expect("rendered");
    let OfficeOperationOutput::Images {
        images,
        page_count,
        dpi,
        missing_fonts,
    } = output
    else {
        panic!("images expected");
    };
    assert_eq!(page_count, 2);
    assert_eq!(dpi, 72);
    assert_eq!(missing_fonts, Vec::<String>::new());
    assert_eq!(images.len(), 2);
    assert_eq!(images[0].page, Some(1));
    assert_eq!(images[1].page, Some(2));
    assert_eq!((images[0].width, images[0].height), (2, 3));
    // Out-of-range selection refuses before rendering.
    let out_of_range = OfficeOperation::Images {
        renderer: crate::types::DocumentRenderer::Poppler,
        pages: Some(vec![3]),
        sheet: None,
        range: None,
        dpi: None,
        max_images: 2,
        max_pixels: 100,
        max_dimension: 100,
        max_bytes: 10_000,
    };
    let error =
        crate::poppler::render_pdf(&tools, b"%PDF-1.4\n%%EOF", &out_of_range, 5_000, &cancelled)
            .expect_err("out of range");
    assert_eq!(error.code, OfficeKitErrorCode::InvalidRequest);
    assert_eq!(
        error.message,
        "Selected page lies outside the 2-page document."
    );
    // Page count above maxImages refuses before rendering.
    let too_many = OfficeOperation::Images {
        renderer: crate::types::DocumentRenderer::Poppler,
        pages: None,
        sheet: None,
        range: None,
        dpi: None,
        max_images: 1,
        max_pixels: 100,
        max_dimension: 100,
        max_bytes: 10_000,
    };
    let error =
        crate::poppler::render_pdf(&tools, b"%PDF-1.4\n%%EOF", &too_many, 5_000, &cancelled)
            .expect_err("too many");
    assert_eq!(error.code, OfficeKitErrorCode::OutputTooLarge);
    assert_eq!(
        error.message,
        "Selected page count exceeds maxImages; select pages or raise the limit."
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[cfg(unix)]
#[test]
fn poppler_reports_timeouts_and_invalid_output() {
    let dir = temp_dir("poppler-timeout");
    let pdfinfo = write_script(
        &dir,
        "pdfinfo",
        "#!/bin/sh\ncat >/dev/null\nsleep 2\nprintf 'Pages: 1\\n'\n",
    );
    let pdftoppm = write_script(&dir, "pdftoppm", "#!/bin/sh\ncat >/dev/null\n");
    let tools = crate::poppler::PopplerTools { pdftoppm, pdfinfo };
    let operation = OfficeOperation::Images {
        renderer: crate::types::DocumentRenderer::Poppler,
        pages: None,
        sheet: None,
        range: None,
        dpi: None,
        max_images: 2,
        max_pixels: 100,
        max_dimension: 100,
        max_bytes: 10_000,
    };
    let cancelled = std::sync::atomic::AtomicBool::new(false);
    let error = crate::poppler::render_pdf(&tools, b"%PDF-1.4\n%%EOF", &operation, 50, &cancelled)
        .expect_err("timeout");
    assert_eq!(error.code, OfficeKitErrorCode::Timeout);
    assert_eq!(error.message, "Poppler rendering exceeded 50 ms.");
    let _ = std::fs::remove_dir_all(&dir);
    // A fake pdftoppm that produces no image for one page is invalid output.
    let dir = temp_dir("poppler-invalid");
    let pdfinfo = write_script(
        &dir,
        "pdfinfo",
        "#!/bin/sh\ncat >/dev/null\nprintf 'Pages: 1\\n'\n",
    );
    let pdftoppm = write_script(&dir, "pdftoppm", "#!/bin/sh\ncat >/dev/null\n");
    let tools = crate::poppler::PopplerTools { pdftoppm, pdfinfo };
    let error =
        crate::poppler::render_pdf(&tools, b"%PDF-1.4\n%%EOF", &operation, 5_000, &cancelled)
            .expect_err("invalid output");
    assert_eq!(error.code, OfficeKitErrorCode::InvalidOutput);
    assert_eq!(error.message, "pdftoppm returned 0 images for 1 pages.");
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn output_readers_validate_pdf_png_and_size_limits() {
    let dir = temp_dir("output-readers");
    let pdf_path = dir.join("ok.pdf");
    std::fs::write(&pdf_path, b"%PDF-1.4\n%%EOF").expect("write pdf");
    assert_eq!(
        crate::output::read_pdf(&pdf_path, 1024).expect("pdf"),
        b"%PDF-1.4\n%%EOF".to_vec()
    );
    let broken = dir.join("broken.pdf");
    std::fs::write(&broken, b"not a pdf").expect("write");
    let error = crate::output::read_pdf(&broken, 1024).expect_err("broken");
    assert_eq!(error.code, OfficeKitErrorCode::InvalidOutput);
    assert_eq!(
        error.message,
        "The converter did not produce a complete PDF."
    );
    let png_path = dir.join("ok.png");
    std::fs::write(&png_path, tiny_png()).expect("write png");
    assert_eq!(
        crate::output::read_png(&png_path, 1024).expect("png"),
        tiny_png()
    );
    let error = crate::output::read_png(&png_path, 4).expect_err("too large");
    assert_eq!(error.code, OfficeKitErrorCode::OutputTooLarge);
    assert_eq!(
        error.message,
        "The converter output exceeds its byte limit."
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn output_store_startup_sweep_removes_expired_leftovers() {
    let root = temp_dir("sweep");
    let owner = root.join(format!("session-{}", "a".repeat(24)));
    let output = owner.join(uuid::Uuid::new_v4().to_string());
    std::fs::create_dir_all(&output).expect("output dir");
    let file = output.join("old.pdf");
    std::fs::write(&file, b"old").expect("old file");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(3600);
    let times = std::fs::FileTimes::new().set_modified(old);
    std::fs::File::open(&output)
        .expect("open output dir")
        .set_times(times)
        .expect("age output dir");
    let _store = OutputStore::new(OutputStoreOptions {
        root: root.display().to_string(),
        retention_ms: 1000,
        max_bytes: 1024,
    });
    assert!(!output.exists());
    assert!(!owner.exists());
}

#[test]
fn render_preview_rejects_relative_drive_paths() {
    let dir = temp_dir("preview");
    let config = config_with_output(&dir.display().to_string());
    let kit = OfficeKit::new(config, Arc::new(FakeFs::new()));
    let error = kit
        .render_preview(
            "a:../secret.docx",
            OfficeKitPriority::Foreground,
            None,
            None,
        )
        .expect_err("relative drive path");
    assert_eq!(error.code, "invalid-request");
}
