// Rust guideline compliant 2026-12-30
//! PDF rasterization with Poppler's `pdfinfo` and `pdftoppm` as short-lived
//! local subprocesses (dsh `office-kit/src/poppler.ts` 1:1).
//!
//! The PDF reaches each process through stdin and `pdftoppm` returns PNG
//! images through stdout, so no file is shared with the process. Each
//! process receives argv only, never a shell command or a caller-supplied
//! path, and is terminated and awaited before its call settles.

use std::io::{Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStderr, ChildStdin, ChildStdout, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use crate::error::{OfficeKitError, OfficeKitErrorCode};
use crate::types::{OfficeImage, OfficeOperation, OfficeOperationOutput};

/// Resolution used when a request omits `dpi` (dsh `DEFAULT_DPI`).
pub const DEFAULT_DPI: u32 = 144;
/// Retained stderr tail of one process (dsh `STDERR_BYTES`).
const STDERR_BYTES: usize = 8192;
/// Retained pdfinfo stdout tail (dsh `PDFINFO_STDOUT_BYTES`).
const PDFINFO_STDOUT_BYTES: usize = 65_536;
/// Bytes written to stdin before checking for cancellation.
const STDIN_CHUNK_BYTES: usize = 65_536;
const PNG_SIGNATURE: [u8; 8] = [0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a];

/// The located Poppler executables.
#[derive(Debug, Clone)]
pub struct PopplerTools {
    /// Absolute path of `pdftoppm`.
    pub pdftoppm: PathBuf,
    /// Absolute path of `pdfinfo`.
    pub pdfinfo: PathBuf,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

/// Whether `path` is an executable regular file.
fn is_executable(path: &Path) -> bool {
    let Ok(metadata) = std::fs::metadata(path) else {
        return false;
    };
    if !metadata.is_file() {
        return false;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        metadata.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        true
    }
}

/// Resolves one configured executable (an absolute path or a bare PATH
/// name) in the Host execution world.
fn resolve_executable(name: &str) -> Result<PathBuf, OfficeKitError> {
    let path = Path::new(name);
    if path.is_absolute() {
        if is_executable(path) {
            return Ok(path.to_path_buf());
        }
    } else if !name.contains(std::path::MAIN_SEPARATOR)
        && let Ok(search) = fr_config::process::var("PATH")
    {
        for directory in std::env::split_paths(&search) {
            let candidate = directory.join(name);
            if is_executable(&candidate) {
                return Ok(candidate);
            }
        }
    }
    Err(OfficeKitError::new(
        OfficeKitErrorCode::Unavailable,
        format!(
            "Poppler was not found: executable \"{name}\" was not found. Install Poppler or configure poppler executable paths."
        ),
    ))
}

/// Locates both Poppler executables (dsh `locatePoppler`).
///
/// # Errors
///
/// `unavailable` when an executable is missing.
pub fn locate_poppler(pdftoppm: &str, pdfinfo: &str) -> Result<PopplerTools, OfficeKitError> {
    Ok(PopplerTools {
        pdftoppm: resolve_executable(pdftoppm)?,
        pdfinfo: resolve_executable(pdfinfo)?,
    })
}

/// The stop reason one process runner records.
#[derive(Debug)]
enum StopReason {
    Timeout(OfficeKitError),
    Cancelled,
    Sink(OfficeKitError),
}

/// The exit facts of one process.
#[derive(Debug, Clone, Copy)]
struct ExitFacts {
    exit_code: Option<i32>,
    signal: Option<i32>,
}

impl ExitFacts {
    fn status_word(self) -> String {
        self.exit_code.map_or_else(
            || {
                self.signal
                    .map_or_else(|| "unknown".to_owned(), |signal| format!("signal {signal}"))
            },
            |code| code.to_string(),
        )
    }
}

/// One process's stdout sink.
type Sink = Box<dyn FnMut(&[u8]) -> Result<(), OfficeKitError> + Send>;

fn kill_child(
    child: &Arc<Mutex<Child>>,
    reason: &Arc<Mutex<Option<StopReason>>>,
    next: StopReason,
) {
    let mut slot = lock(reason);
    if slot.is_none() {
        *slot = Some(next);
    }
    drop(slot);
    let mut child = lock(child);
    let _ = child.kill();
}

fn spawn_writer(stdin: Option<ChildStdin>, input: Vec<u8>) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let Some(mut stdin) = stdin else {
            return;
        };
        for chunk in input.chunks(STDIN_CHUNK_BYTES) {
            if stdin.write_all(chunk).is_err() {
                return;
            }
        }
        drop(stdin);
    })
}

fn spawn_stdout(
    stdout: Option<ChildStdout>,
    child: Arc<Mutex<Child>>,
    stop_reason: Arc<Mutex<Option<StopReason>>>,
    mut sink: Sink,
) -> std::thread::JoinHandle<()> {
    std::thread::spawn(move || {
        let Some(mut stdout) = stdout else {
            return;
        };
        let mut buffer = vec![0_u8; STDIN_CHUNK_BYTES];
        loop {
            match stdout.read(&mut buffer) {
                Ok(0) => return,
                Ok(count) => {
                    if let Err(error) = sink(&buffer[..count]) {
                        kill_child(&child, &stop_reason, StopReason::Sink(error));
                        return;
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => return,
            }
        }
    })
}

fn spawn_stderr(stderr: Option<ChildStderr>) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let Some(mut stderr) = stderr else {
            return String::new();
        };
        let mut tail: Vec<u8> = Vec::new();
        let mut buffer = [0_u8; 4096];
        loop {
            match stderr.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => {
                    tail.extend_from_slice(&buffer[..count]);
                    if tail.len() > STDERR_BYTES {
                        let overflow = tail.len() - STDERR_BYTES;
                        tail.drain(..overflow);
                    }
                }
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
        String::from_utf8_lossy(&tail).into_owned()
    })
}

fn wait_for_exit(
    child: &Arc<Mutex<Child>>,
    stop_reason: &Arc<Mutex<Option<StopReason>>>,
    cancelled: &AtomicBool,
    deadline: Instant,
) -> ExitFacts {
    loop {
        let exited = {
            let mut child = lock(child);
            child.try_wait().ok().flatten()
        };
        if let Some(status) = exited {
            return ExitFacts {
                exit_code: status.code(),
                #[cfg(unix)]
                signal: {
                    use std::os::unix::process::ExitStatusExt as _;
                    status.signal()
                },
                #[cfg(not(unix))]
                signal: None,
            };
        }
        if cancelled.load(Ordering::SeqCst) {
            kill_child(child, stop_reason, StopReason::Cancelled);
        } else if Instant::now() >= deadline {
            let timeout = OfficeKitError::new(
                OfficeKitErrorCode::Timeout,
                "Poppler rendering exceeded its deadline.",
            );
            kill_child(child, stop_reason, StopReason::Timeout(timeout));
        }
        std::thread::park_timeout(Duration::from_millis(5));
    }
}

/// Runs one Poppler process with `input` on stdin to completion, killing it
/// on the shared deadline, disposal cancellation, or a sink error.
fn run_process(
    program: &Path,
    args: &[String],
    input: &[u8],
    deadline: Instant,
    cancelled: &AtomicBool,
    sink: Sink,
) -> Result<(ExitFacts, String), OfficeKitError> {
    if cancelled.load(Ordering::SeqCst) {
        return Err(OfficeKitError::unavailable(
            "The document converter is unavailable.",
        ));
    }
    let mut command = Command::new(program);
    command
        .args(args)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(parent) = program.parent() {
        command.current_dir(parent);
    }
    let mut child = command.spawn().map_err(|error| {
        OfficeKitError::new(
            OfficeKitErrorCode::Unavailable,
            format!("Poppler process could not start: {error}"),
        )
    })?;
    let stdin = child.stdin.take();
    let stdout = child.stdout.take();
    let stderr = child.stderr.take();
    let child = Arc::new(Mutex::new(child));
    let stop_reason: Arc<Mutex<Option<StopReason>>> = Arc::new(Mutex::new(None));
    let writer = spawn_writer(stdin, input.to_vec());
    let stdout_thread = spawn_stdout(stdout, Arc::clone(&child), Arc::clone(&stop_reason), sink);
    let stderr_thread = spawn_stderr(stderr);
    let facts = wait_for_exit(&child, &stop_reason, cancelled, deadline);
    let _ = writer.join();
    let _ = stdout_thread.join();
    let stderr_text = stderr_thread.join().unwrap_or_default();
    let reason = lock(&stop_reason).take();
    if let Some(reason) = reason {
        return match reason {
            StopReason::Timeout(error) | StopReason::Sink(error) => Err(error),
            StopReason::Cancelled => Err(OfficeKitError::unavailable(
                "The document converter is unavailable.",
            )),
        };
    }
    Ok((facts, stderr_text))
}

/// A `PngSplitter`'s parsed image plus its declared dimensions.
#[derive(Debug, Clone)]
pub struct SplitPng {
    pub png: Vec<u8>,
    pub width: u32,
    pub height: u32,
}

/// Splits concatenated PNG streams at chunk boundaries as bytes arrive
/// (dsh `PngSplitter`).
pub struct PngSplitter {
    pub images: Vec<SplitPng>,
    parts: Vec<u8>,
    header: [u8; 8],
    header_bytes: usize,
    chunk_bytes: usize,
    chunk_type: [u8; 4],
    in_image: bool,
    total: u64,
    max_bytes: u64,
}

impl PngSplitter {
    pub const fn new(max_bytes: u64) -> Self {
        Self {
            images: Vec::new(),
            parts: Vec::new(),
            header: [0; 8],
            header_bytes: 0,
            chunk_bytes: 0,
            chunk_type: [0; 4],
            in_image: false,
            total: 0,
            max_bytes,
        }
    }

    pub fn push(&mut self, data: &[u8]) -> Result<(), OfficeKitError> {
        self.total = self
            .total
            .saturating_add(u64::try_from(data.len()).unwrap_or(u64::MAX));
        if self.total > self.max_bytes {
            return Err(OfficeKitError::new(
                OfficeKitErrorCode::OutputTooLarge,
                format!(
                    "The rendered images exceed the {}-byte limit.",
                    self.max_bytes
                ),
            ));
        }
        let mut offset = 0;
        while offset < data.len() {
            if self.chunk_bytes > 0 {
                let take = self.chunk_bytes.min(data.len() - offset);
                self.parts.extend_from_slice(&data[offset..offset + take]);
                offset += take;
                self.chunk_bytes -= take;
                if self.chunk_bytes == 0 && &self.chunk_type == b"IEND" {
                    self.complete_image()?;
                }
                continue;
            }
            let take = (8 - self.header_bytes).min(data.len() - offset);
            self.header[self.header_bytes..self.header_bytes + take]
                .copy_from_slice(&data[offset..offset + take]);
            self.parts.extend_from_slice(&data[offset..offset + take]);
            offset += take;
            self.header_bytes += take;
            if self.header_bytes == 8 {
                self.read_header()?;
            }
        }
        Ok(())
    }

    fn read_header(&mut self) -> Result<(), OfficeKitError> {
        self.header_bytes = 0;
        if !self.in_image {
            if self.header != PNG_SIGNATURE {
                return Err(OfficeKitError::new(
                    OfficeKitErrorCode::InvalidOutput,
                    "pdftoppm did not produce a PNG image.",
                ));
            }
            self.in_image = true;
            self.chunk_type = [0; 4];
            return Ok(());
        }
        let length = u32::from_be_bytes([
            self.header[0],
            self.header[1],
            self.header[2],
            self.header[3],
        ]);
        self.chunk_type.copy_from_slice(&self.header[4..8]);
        self.chunk_bytes = usize::try_from(length)
            .unwrap_or(usize::MAX)
            .saturating_add(4);
        Ok(())
    }

    fn complete_image(&mut self) -> Result<(), OfficeKitError> {
        let png = std::mem::take(&mut self.parts);
        self.in_image = false;
        if png.len() < 24 {
            return Err(OfficeKitError::new(
                OfficeKitErrorCode::InvalidOutput,
                "pdftoppm did not produce a complete PNG image.",
            ));
        }
        let width = u32::from_be_bytes([png[16], png[17], png[18], png[19]]);
        let height = u32::from_be_bytes([png[20], png[21], png[22], png[23]]);
        self.images.push(SplitPng { png, width, height });
        Ok(())
    }
}

/// Parses the page count from the last `Pages:` line (dsh `parsePageCount`).
pub fn parse_page_count(stdout: &str) -> Result<u64, OfficeKitError> {
    let mut found: Option<u64> = None;
    for line in stdout.lines() {
        let line = line.trim_end_matches('\r');
        let Some(rest) = line.strip_prefix("Pages:") else {
            continue;
        };
        let trimmed = rest.trim();
        if trimmed.is_empty() || !trimmed.bytes().all(|byte| byte.is_ascii_digit()) {
            continue;
        }
        if let Ok(count) = trimmed.parse::<u64>() {
            found = Some(count);
        }
    }
    found.ok_or_else(|| {
        OfficeKitError::new(
            OfficeKitErrorCode::InvalidOutput,
            "pdfinfo did not report the page count.",
        )
    })
}

/// Appends bytes to a bounded tail buffer.
fn push_tail(buffer: &mut Vec<u8>, data: &[u8], cap: usize) {
    buffer.extend_from_slice(data);
    if buffer.len() > cap {
        let overflow = buffer.len() - cap;
        buffer.drain(..overflow);
    }
}

fn pdf_page_count(
    tools: &PopplerTools,
    pdf: &[u8],
    deadline: Instant,
    cancelled: &AtomicBool,
    timeout_ms: u64,
) -> Result<u64, OfficeKitError> {
    let timeout_error = || {
        OfficeKitError::new(
            OfficeKitErrorCode::Timeout,
            format!("Poppler rendering exceeded {timeout_ms} ms."),
        )
    };
    let pdfinfo_stdout = Arc::new(Mutex::new(Vec::<u8>::new()));
    let sink_stdout = Arc::clone(&pdfinfo_stdout);
    let (facts, _stderr) = run_process(
        &tools.pdfinfo,
        &["-".to_owned()],
        pdf,
        deadline,
        cancelled,
        Box::new(move |chunk| {
            push_tail(&mut lock(&sink_stdout), chunk, PDFINFO_STDOUT_BYTES);
            Ok(())
        }),
    )
    .map_err(|error| {
        if error.code == OfficeKitErrorCode::Timeout {
            timeout_error()
        } else {
            error
        }
    })?;
    if facts.exit_code != Some(0) {
        if facts.exit_code == Some(1) {
            return Err(OfficeKitError::new(
                OfficeKitErrorCode::InvalidDocument,
                "Poppler could not open the PDF.",
            ));
        }
        return Err(OfficeKitError::new(
            OfficeKitErrorCode::Failed,
            format!("pdfinfo failed with exit {}.", facts.status_word()),
        ));
    }
    let stdout_text = String::from_utf8_lossy(&lock(&pdfinfo_stdout)).into_owned();
    let page_count = parse_page_count(&stdout_text)?;
    if page_count < 1 {
        return Err(OfficeKitError::new(
            OfficeKitErrorCode::InvalidDocument,
            "The document contains no renderable pages.",
        ));
    }
    Ok(page_count)
}

fn selected_pages(
    pages: Option<&[u64]>,
    page_count: u64,
    max_images: u64,
) -> Result<Vec<u64>, OfficeKitError> {
    match pages {
        None => {
            if page_count > max_images {
                return Err(OfficeKitError::new(
                    OfficeKitErrorCode::OutputTooLarge,
                    "Selected page count exceeds maxImages; select pages or raise the limit.",
                ));
            }
            Ok((1..=page_count).collect())
        }
        Some(pages) => {
            let mut sorted = pages.to_vec();
            sorted.sort_unstable();
            if let Some(max) = sorted.last()
                && *max > page_count
            {
                return Err(OfficeKitError::invalid_request(format!(
                    "Selected page lies outside the {page_count}-page document."
                )));
            }
            Ok(sorted)
        }
    }
}

fn page_runs(selected: Vec<u64>) -> Vec<(u64, u64)> {
    let mut runs: Vec<(u64, u64)> = Vec::new();
    for page in selected {
        if let Some(last) = runs.last_mut()
            && last.1.saturating_add(1) == page
        {
            last.1 = page;
        } else {
            runs.push((page, page));
        }
    }
    runs
}

struct RenderContext<'a> {
    tools: &'a PopplerTools,
    pdf: &'a [u8],
    dpi: u32,
    deadline: Instant,
    cancelled: &'a AtomicBool,
    timeout_ms: u64,
}

fn render_run(
    context: &RenderContext<'_>,
    first: u64,
    last: u64,
    remaining: u64,
) -> Result<Vec<SplitPng>, OfficeKitError> {
    let timeout_error = || {
        OfficeKitError::new(
            OfficeKitErrorCode::Timeout,
            format!("Poppler rendering exceeded {} ms.", context.timeout_ms),
        )
    };
    let splitter = Arc::new(Mutex::new(PngSplitter::new(remaining)));
    let sink_splitter = Arc::clone(&splitter);
    let (facts, _stderr) = run_process(
        &context.tools.pdftoppm,
        &[
            "-png".to_owned(),
            "-cropbox".to_owned(),
            "-r".to_owned(),
            context.dpi.to_string(),
            "-f".to_owned(),
            first.to_string(),
            "-l".to_owned(),
            last.to_string(),
            "-".to_owned(),
        ],
        context.pdf,
        context.deadline,
        context.cancelled,
        Box::new(move |chunk| lock(&sink_splitter).push(chunk)),
    )
    .map_err(|error| {
        if error.code == OfficeKitErrorCode::Timeout {
            timeout_error()
        } else {
            error
        }
    })?;
    if facts.exit_code != Some(0) {
        if facts.exit_code == Some(1) {
            return Err(OfficeKitError::new(
                OfficeKitErrorCode::InvalidDocument,
                "Poppler could not open the PDF.",
            ));
        }
        return Err(OfficeKitError::new(
            OfficeKitErrorCode::Failed,
            format!("pdftoppm failed with exit {}.", facts.status_word()),
        ));
    }
    let pngs = {
        let mut guard = lock(&splitter);
        if !guard.parts.is_empty() {
            return Err(OfficeKitError::new(
                OfficeKitErrorCode::InvalidOutput,
                "pdftoppm output ended inside a PNG image.",
            ));
        }
        std::mem::take(&mut guard.images)
    };
    let expected = last.saturating_sub(first).saturating_add(1);
    if u64::try_from(pngs.len()).unwrap_or(u64::MAX) != expected {
        return Err(OfficeKitError::new(
            OfficeKitErrorCode::InvalidOutput,
            format!(
                "pdftoppm returned {} images for {expected} pages.",
                pngs.len()
            ),
        ));
    }
    Ok(pngs)
}

fn validate_run_images(
    pngs: Vec<SplitPng>,
    first: u64,
    max_dimension: u64,
    max_pixels: u64,
    remaining: &mut u64,
    images: &mut Vec<OfficeImage>,
) -> Result<(), OfficeKitError> {
    for (index, image) in pngs.into_iter().enumerate() {
        let page = first + u64::try_from(index).unwrap_or(0);
        let width = u64::from(image.width);
        let height = u64::from(image.height);
        if width > max_dimension
            || height > max_dimension
            || width.saturating_mul(height) > max_pixels
        {
            return Err(OfficeKitError::new(
                OfficeKitErrorCode::OutputTooLarge,
                format!(
                    "Page {page} rendered at {width}x{height} px, above maxPixels or maxDimension; reduce DPI or raise the image limits."
                ),
            ));
        }
        let len = u64::try_from(image.png.len()).unwrap_or(u64::MAX);
        *remaining = remaining.saturating_sub(len);
        images.push(OfficeImage {
            png: image.png,
            width: image.width,
            height: image.height,
            page: Some(page),
            sheet: None,
            range: None,
        });
    }
    Ok(())
}

/// Renders selected PDF pages with Poppler under one deadline (dsh
/// `renderPdf`).
///
/// # Errors
///
/// `invalid-request` for an out-of-range selection, `output-too-large`
/// above a count, pixel, dimension, or byte limit, `invalid-document` when
/// Poppler cannot open the PDF, `invalid-output` for unexpected Poppler
/// output, `timeout` past the deadline, and `failed` for other process
/// failures.
pub fn render_pdf(
    tools: &PopplerTools,
    pdf: &[u8],
    operation: &OfficeOperation,
    timeout_ms: u64,
    cancelled: &AtomicBool,
) -> Result<OfficeOperationOutput, OfficeKitError> {
    let OfficeOperation::Images {
        pages,
        dpi,
        max_images,
        max_pixels,
        max_dimension,
        max_bytes,
        ..
    } = operation
    else {
        return Err(OfficeKitError::invalid_request(
            "Poppler renders images only.",
        ));
    };
    let dpi = dpi.unwrap_or(DEFAULT_DPI);
    if let Some(pages) = pages
        && u64::try_from(pages.len()).unwrap_or(u64::MAX) > *max_images
    {
        return Err(OfficeKitError::new(
            OfficeKitErrorCode::OutputTooLarge,
            "Selected page count exceeds maxImages.",
        ));
    }
    let deadline = Instant::now() + Duration::from_millis(timeout_ms);
    let page_count = pdf_page_count(tools, pdf, deadline, cancelled, timeout_ms)?;
    let selected = selected_pages(pages.as_deref(), page_count, *max_images)?;
    let runs = page_runs(selected);
    let mut images: Vec<OfficeImage> = Vec::new();
    let mut remaining = *max_bytes;
    let context = RenderContext {
        tools,
        pdf,
        dpi,
        deadline,
        cancelled,
        timeout_ms,
    };
    for (first, last) in runs {
        let pngs = render_run(&context, first, last, remaining)?;
        validate_run_images(
            pngs,
            first,
            *max_dimension,
            *max_pixels,
            &mut remaining,
            &mut images,
        )?;
    }
    Ok(OfficeOperationOutput::Images {
        images,
        page_count,
        dpi,
        missing_fonts: Vec::new(),
    })
}
