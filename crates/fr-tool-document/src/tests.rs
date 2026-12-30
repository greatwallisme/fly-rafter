// Rust guideline compliant 2026-12-30
//! Tests for the Office tools: argument rules, result content, activation
//! rules, and the tool bodies over a scripted backend.

use std::collections::HashMap;
use std::sync::Mutex;

use serde_json::{Value, json};

use crate::activation::{
    DOCUMENT_TOOL_NAMES, TOOL_SOURCE, on_agent_created, on_session_event, on_tools_result,
};
use crate::config::{Config, resolve_config};
use crate::content::{render_file_content, render_images_content};
use crate::error::BodyError;
use crate::execute::{execute_convert, execute_recalculate, execute_render, present_call};
use crate::formats::{
    OfficeConvertArgs, OfficeFamily, OfficeOperationName, OfficeRenderArgs, OfficeToolName,
    check_conversion_arguments, check_parameter_names, check_render_arguments, extension_of,
    input_family,
};
use crate::schema;
use crate::seams::{
    AttachmentFailure, AttachmentLimits, Backend, FsFailure, FsInfo, FsTarget, ImageRef,
    OfficeFailure, Route, SaveImage, SubagentFailure,
};

struct FakeState {
    files: HashMap<String, (String, Vec<u8>)>,
    office: Vec<Result<Value, OfficeFailure>>,
    saved: Vec<Vec<SaveImage>>,
    root: Result<String, SubagentFailure>,
    output_directory: String,
    host_path_maps: bool,
    modalities: Vec<String>,
    route: Option<Route>,
    agent_tools: Vec<(String, String, Vec<String>)>,
    header_tools: HashMap<String, Vec<String>>,
    live: Vec<String>,
}

impl Default for FakeState {
    fn default() -> Self {
        Self {
            files: HashMap::new(),
            office: Vec::new(),
            saved: Vec::new(),
            root: Ok("s1".to_owned()),
            output_directory: String::new(),
            host_path_maps: false,
            modalities: Vec::new(),
            route: None,
            agent_tools: Vec::new(),
            header_tools: HashMap::new(),
            live: Vec::new(),
        }
    }
}

struct FakeBackend {
    state: Mutex<FakeState>,
}

impl FakeBackend {
    fn new() -> Self {
        Self {
            state: Mutex::new(FakeState {
                output_directory: "/host/office-out".to_owned(),
                host_path_maps: true,
                modalities: vec!["text".to_owned(), "image".to_owned()],
                route: Some(Route {
                    provider: "p".to_owned(),
                    model: "m".to_owned(),
                }),
                ..FakeState::default()
            }),
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, FakeState> {
        self.state.lock().expect("state")
    }
}

impl Backend for FakeBackend {
    fn working_directory_ensure(&self, _agent: &str) -> Result<String, String> {
        Ok("/ws".to_owned())
    }

    fn fs_resolve(&self, path: &str, cwd: &str) -> Result<FsTarget, FsFailure> {
        let resolved = if path.starts_with('/') {
            path.to_owned()
        } else {
            format!("{cwd}/{path}")
        };
        Ok(FsTarget {
            target_key: resolved.clone(),
            display_path: resolved,
        })
    }

    fn fs_stat(&self, target: &FsTarget) -> Result<Option<FsInfo>, FsFailure> {
        Ok(self
            .state()
            .files
            .get(&target.target_key)
            .map(|(version, bytes)| FsInfo {
                version: version.clone(),
                kind: "file".to_owned(),
                size: Some(u64::try_from(bytes.len()).unwrap_or(0)),
            }))
    }

    fn fs_read_byte_range(
        &self,
        _target: &FsTarget,
        _offset: u64,
        _length: u64,
    ) -> Result<Vec<u8>, FsFailure> {
        Ok(vec![b'x'])
    }

    fn fs_process_path_from_host_path(&self, path: &str) -> Option<String> {
        self.state().host_path_maps.then(|| path.to_owned())
    }

    fn office_call(&self, method: u32, _payload: &Value) -> Result<Value, OfficeFailure> {
        if method == fr_wire::services::office_kit::METHOD_OUTPUT_DIRECTORY {
            return Ok(json!({ "outputDirectory": self.state().output_directory }));
        }
        self.state().office.remove(0)
    }

    fn attachment_limits(&self) -> Result<AttachmentLimits, String> {
        Ok(AttachmentLimits {
            image_bytes: 1024,
            images_per_message: 20,
            message_image_bytes: 4096,
            image_pixels: 8_388_608,
            image_dimension: 8192,
        })
    }

    fn save_images(&self, images: &[SaveImage]) -> Result<Vec<ImageRef>, AttachmentFailure> {
        self.state().saved.push(images.to_vec());
        Ok(images
            .iter()
            .enumerate()
            .map(|(index, image)| ImageRef {
                attachment_id: format!("sha256:{index}"),
                media_type: "image/png".to_owned(),
                bytes: u64::try_from(image.data.len()).unwrap_or(0),
                width: 2,
                height: 3,
                original_dimensions: None,
            })
            .collect())
    }

    fn llm_input_modalities(&self, _provider: &str, _model: &str) -> Result<Vec<String>, String> {
        Ok(self.state().modalities.clone())
    }

    fn subagents_root_of(&self, _agent: &str) -> Result<String, SubagentFailure> {
        self.state().root.clone()
    }

    fn set_agent_tools(&self, agent: &str, source: &str, names: &[String]) -> Result<(), String> {
        self.state()
            .agent_tools
            .push((agent.to_owned(), source.to_owned(), names.to_vec()));
        Ok(())
    }

    fn request_header_tools(&self, session: &str) -> Result<Vec<String>, String> {
        Ok(self
            .state()
            .header_tools
            .get(session)
            .cloned()
            .unwrap_or_default())
    }

    fn request_header_route(&self, _session: &str) -> Result<Option<Route>, String> {
        Ok(self.state().route.clone())
    }

    fn live_agents(&self) -> Result<Vec<String>, String> {
        Ok(self.state().live.clone())
    }
}

fn tiny_png_base64() -> String {
    // The 2x3 PNG used by the office-kit tests (signature + IHDR + IEND).
    fr_wire::base64::encode_base64(&tiny_png())
}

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

fn call_frame(arguments: &Value) -> Value {
    json!({
        "call": {
            "name": "document_render",
            "arguments": arguments,
            "agent": "s1",
            "route": { "provider": "p", "model": "m" },
        }
    })
}

fn with_file(backend: &FakeBackend, path: &str) {
    backend
        .state()
        .files
        .insert(path.to_owned(), ("v1".to_owned(), vec![1, 2, 3]));
}

#[test]
fn formats_validate_arguments_and_families() {
    assert_eq!(extension_of("/a/b.DOCX"), "docx");
    assert_eq!(extension_of("README"), "");
    assert_eq!(
        input_family(OfficeOperationName::Render, "a.pdf").expect("pdf"),
        OfficeFamily::Pdf
    );
    let error = input_family(OfficeOperationName::Convert, "a.pdf").expect_err("pdf convert");
    assert_eq!(error.code.as_deref(), Some("INVALID_ARGS"));
    assert!(error.message.starts_with("invalid arguments: "));
    assert!(
        error
            .message
            .contains("cannot convert \"a.pdf\": convert accepts")
    );
    let error = input_family(OfficeOperationName::Recalculate, "a.docx").expect_err("recalc");
    assert!(error.message.contains(
        "cannot recalculate \"a.docx\": recalculate accepts xls, xlsx, or ods workbooks"
    ));
    check_render_arguments(
        &OfficeRenderArgs {
            input: "a.docx".to_owned(),
            pages: Some(vec![1, 1]),
            sheet: None,
            range: None,
            dpi: None,
            renderer: None,
        },
        OfficeFamily::Text,
    )
    .expect_err("duplicate pages");
    check_render_arguments(
        &OfficeRenderArgs {
            input: "a.pdf".to_owned(),
            pages: None,
            sheet: None,
            range: Some("A1".to_owned()),
            dpi: None,
            renderer: None,
        },
        OfficeFamily::Pdf,
    )
    .expect_err("range without sheet");
    check_render_arguments(
        &OfficeRenderArgs {
            input: "a.docx".to_owned(),
            pages: None,
            sheet: None,
            range: None,
            dpi: Some(23),
            renderer: None,
        },
        OfficeFamily::Text,
    )
    .expect_err("dpi");
    check_render_arguments(
        &OfficeRenderArgs {
            input: "a.docx".to_owned(),
            pages: None,
            sheet: None,
            range: None,
            dpi: None,
            renderer: Some("poppler".to_owned()),
        },
        OfficeFamily::Text,
    )
    .expect_err("poppler");
    check_conversion_arguments(
        &OfficeConvertArgs {
            input: "a.docx".to_owned(),
            format: "xlsx".to_owned(),
            sheet: None,
        },
        OfficeFamily::Text,
    )
    .expect_err("format family");
    let error = check_parameter_names(
        OfficeToolName::Convert,
        &json!({ "input": "a.docx", "format": "pdf", "dpi": 100 }),
    )
    .expect_err("dpi belongs to render");
    assert_eq!(
        error.message,
        "invalid arguments: dpi applies only to document_render"
    );
    let error = check_parameter_names(
        OfficeToolName::Render,
        &json!({ "input": "a.docx", "bogus": 1 }),
    )
    .expect_err("bogus");
    assert_eq!(
        error.message,
        "invalid arguments: document_render does not accept bogus"
    );
}

#[test]
fn config_defaults_and_validation() {
    let config = resolve_config(&json!({})).expect("defaults");
    assert_eq!(config, Config::default());
    assert_eq!(config.activation_skills, vec!["office"]);
    assert_eq!(config.max_images, 20);
    resolve_config(&json!({ "activation-skills": [] })).expect_err("empty");
    resolve_config(&json!({ "activation-skills": ["Not_Kebab"] })).expect_err("kebab");
    resolve_config(&json!({ "max-images": 0 })).expect_err("min");
}

#[test]
fn render_returns_attachment_references_and_content() {
    let backend = FakeBackend::new();
    with_file(&backend, "/ws/a.pdf");
    let png = tiny_png_base64();
    backend.state().office.push(Ok(json!({
        "images": [
            { "png": png, "width": 2, "height": 3, "page": 1 },
        ],
        "pageCount": 2,
        "dpi": 144,
        "missingFonts": ["Font A"],
        "renderer": "poppler",
    })));
    let config = Config::default();
    let value = execute_render(
        &backend,
        &config,
        &call_frame(&json!({ "input": "a.pdf", "pages": [1] })),
    )
    .expect("render");
    assert_eq!(value["operation"], json!("render"));
    assert_eq!(value["path"], json!("/ws/a.pdf"));
    assert_eq!(value["pageCount"], json!(2));
    assert_eq!(value["dpi"], json!(144));
    assert_eq!(value["renderer"], json!("poppler"));
    assert_eq!(value["missingFonts"], json!(["Font A"]));
    let image = &value["images"][0];
    assert_eq!(image["attachmentId"], json!("sha256:0"));
    assert_eq!(image["mediaType"], json!("image/png"));
    assert_eq!(image["page"], json!(1));
    assert_eq!(
        image["bytes"],
        json!(u64::try_from(tiny_png().len()).unwrap_or(0))
    );
    let saved = backend.state().saved.clone();
    assert_eq!(saved.len(), 1);
    assert_eq!(saved[0][0].name, "a.pdf-1.png");
    let blocks = render_images_content(&value);
    assert_eq!(
        blocks[0]["text"],
        json!(
            "Rendered 1 image of /ws/a.pdf (2 in the document) at 144 DPI with poppler.\nFonts not installed and substituted: Font A."
        )
    );
    assert_eq!(blocks[1]["text"], json!("Page 1: 2x3 px"));
    assert_eq!(blocks[2]["type"], json!("image"));
    assert_eq!(blocks[2]["attachment"]["attachmentId"], json!("sha256:0"));
}

#[test]
fn render_failures_map_to_the_dsh_codes_and_hints() {
    let backend = FakeBackend::new();
    with_file(&backend, "/ws/a.pdf");
    backend.state().office.push(Err(OfficeFailure {
        name: "OfficeKitError".to_owned(),
        code: "unavailable".to_owned(),
        message: "Poppler was not found.".to_owned(),
    }));
    let error = execute_render(
        &backend,
        &Config::default(),
        &call_frame(&json!({ "input": "a.pdf", "renderer": "poppler" })),
    )
    .expect_err("unavailable");
    assert_eq!(error.code.as_deref(), Some("OFFICE_UNAVAILABLE"));
    assert!(
        error
            .message
            .ends_with(" Omit renderer, or choose libreoffice.")
    );
    // Missing model route.
    let backend = FakeBackend::new();
    with_file(&backend, "/ws/a.pdf");
    backend.state().route = None;
    let error = execute_render(
        &backend,
        &Config::default(),
        &json!({ "call": { "arguments": { "input": "a.pdf" }, "agent": "s1" } }),
    )
    .expect_err("route");
    assert_eq!(error.code.as_deref(), Some("TOOL_CONTEXT_UNAVAILABLE"));
    assert!(
        error
            .message
            .contains("the current model route could not be resolved")
    );
    // Text-only model.
    let backend = FakeBackend::new();
    with_file(&backend, "/ws/a.pdf");
    backend.state().modalities = vec!["text".to_owned()];
    let error = execute_render(
        &backend,
        &Config::default(),
        &call_frame(&json!({ "input": "a.pdf" })),
    )
    .expect_err("images unsupported");
    assert_eq!(error.code.as_deref(), Some("MODEL_DOES_NOT_SUPPORT_IMAGES"));
    // Agent-less call.
    let error = execute_render(
        &FakeBackend::new(),
        &Config::default(),
        &json!({ "call": { "arguments": { "input": "a.pdf" } } }),
    )
    .expect_err("agent");
    assert_eq!(error.code.as_deref(), Some("TOOL_CONTEXT_UNAVAILABLE"));
    assert!(
        error
            .message
            .contains("Office tools run only in an Agent step")
    );
}

#[test]
fn convert_saves_the_output_under_the_root_owner_and_reports_the_file() {
    let backend = FakeBackend::new();
    with_file(&backend, "/ws/report.docx");
    backend.state().root = Ok("root-session".to_owned());
    backend.state().office.push(Ok(json!({
        "path": "/host/office-out/session-abc/uuid/report.pdf",
        "bytes": 42,
        "pageCount": 3,
        "missingFonts": [],
    })));
    let value = execute_convert(
        &backend,
        &call_frame(&json!({ "input": "report.docx", "format": "pdf" })),
    )
    .expect("convert");
    assert_eq!(value["operation"], json!("convert"));
    assert_eq!(value["path"], json!("/ws/report.docx"));
    assert_eq!(
        value["file"],
        json!("/host/office-out/session-abc/uuid/report.pdf")
    );
    assert_eq!(value["format"], json!("pdf"));
    assert_eq!(value["bytes"], json!(42));
    assert_eq!(value["pageCount"], json!(3));
    let blocks = render_file_content(&value);
    assert_eq!(
        blocks[0]["text"],
        json!(
            "Converted /ws/report.docx to pdf (42 bytes, 3 pages): /host/office-out/session-abc/uuid/report.pdf\nCopy this temporary file to its destination with the shell now; it may be deleted after a retention period or to free space, and it is deleted when this conversation ends."
        )
    );
    // A disposed tree root falls back to the calling session.
    let backend = FakeBackend::new();
    with_file(&backend, "/ws/report.docx");
    backend.state().root = Err(SubagentFailure {
        code: "UNAUTHORIZED".to_owned(),
        message: "unauthorized".to_owned(),
    });
    backend.state().office.push(Ok(json!({
        "path": "/host/office-out/x/y/report.pdf",
        "bytes": 1,
        "missingFonts": [],
    })));
    execute_convert(
        &backend,
        &call_frame(&json!({ "input": "report.docx", "format": "pdf" })),
    )
    .expect("fallback owner");
    // Remote workspace refuses before converting.
    let backend = FakeBackend::new();
    with_file(&backend, "/ws/report.docx");
    backend.state().host_path_maps = false;
    let error = execute_convert(
        &backend,
        &call_frame(&json!({ "input": "report.docx", "format": "pdf" })),
    )
    .expect_err("remote workspace");
    assert_eq!(
        error.code.as_deref(),
        Some("OFFICE_UNSUPPORTED_REMOTE_WORKSPACE")
    );
    assert!(
        error
            .message
            .contains("converted files are not available when the workspace is on a remote host")
    );
}

#[test]
fn recalculate_reports_its_operation_and_content() {
    let backend = FakeBackend::new();
    with_file(&backend, "/ws/book.xlsx");
    backend.state().root = Ok("s1".to_owned());
    backend.state().office.push(Ok(json!({
        "path": "/host/office-out/x/y/book.xlsx",
        "bytes": 7,
        "missingFonts": [],
    })));
    let value = execute_recalculate(
        &backend,
        &call_frame(&json!({ "input": "book.xlsx", "format": "xlsx" })),
    )
    .expect("recalculate");
    assert_eq!(value["operation"], json!("recalculate"));
    assert_eq!(value["format"], json!("xlsx"));
    let blocks = render_file_content(&value);
    assert!(
        blocks[0]["text"]
            .as_str()
            .expect("text")
            .starts_with("Recalculated /ws/book.xlsx to xlsx (7 bytes):")
    );
}

#[test]
fn present_call_matches_the_dsh_cards() {
    assert_eq!(
        present_call(OfficeToolName::Render, &json!({ "input": "a.pdf" })),
        json!({ "card": "generic", "title": "Render a.pdf", "kind": "read", "locations": [{ "path": "a.pdf" }] })
    );
    assert_eq!(
        present_call(
            OfficeToolName::Convert,
            &json!({ "input": "a.docx", "format": "pdf" })
        ),
        json!({ "card": "generic", "title": "Convert a.docx to pdf", "kind": "other", "locations": [{ "path": "a.docx" }] })
    );
    assert_eq!(
        present_call(OfficeToolName::Recalculate, &json!({ "input": "a.xlsx" })),
        json!({ "card": "generic", "title": "Recalculate a.xlsx", "kind": "other", "locations": [{ "path": "a.xlsx" }] })
    );
}

#[test]
fn activation_follows_skill_loads_and_request_headers() {
    let backend = FakeBackend::new();
    let config =
        resolve_config(&json!({ "activation-skills": ["office", "spreadsheets"] })).expect("cfg");
    on_tools_result(
        &backend,
        &config,
        serde_json::to_vec(&json!({
            "call": { "name": "skill", "agent": "a1", "arguments": { "name": "office" } },
            "result": { "kind": "success" }
        }))
        .expect("encode")
        .as_slice(),
    );
    on_tools_result(
        &backend,
        &config,
        serde_json::to_vec(&json!({
            "call": { "name": "skill", "agent": "a2", "arguments": { "name": "office" } },
            "result": { "kind": "failure" }
        }))
        .expect("encode")
        .as_slice(),
    );
    on_session_event(
        &backend,
        &config,
        serde_json::to_vec(&json!({
            "sessionId": "a3",
            "event": {
                "type": "user/message",
                "data": { "source": { "kind": "skill-invocation", "name": "spreadsheets" } }
            }
        }))
        .expect("encode")
        .as_slice(),
    );
    backend.state().header_tools.insert(
        "a4".to_owned(),
        vec!["office_render".to_owned(), "read".to_owned()],
    );
    on_agent_created(
        &backend,
        serde_json::to_vec(&json!({ "sessionId": "a4" }))
            .expect("encode")
            .as_slice(),
    );
    let calls = backend.state().agent_tools.clone();
    let expected: Vec<String> = DOCUMENT_TOOL_NAMES
        .iter()
        .map(|name| (*name).to_owned())
        .collect();
    assert_eq!(calls.len(), 3);
    assert_eq!(
        calls[0],
        ("a1".to_owned(), TOOL_SOURCE.to_owned(), expected.clone())
    );
    assert_eq!(
        calls[1],
        ("a3".to_owned(), TOOL_SOURCE.to_owned(), expected.clone())
    );
    assert_eq!(
        calls[2],
        ("a4".to_owned(), TOOL_SOURCE.to_owned(), expected)
    );
}

#[test]
fn tool_descriptions_and_schemas_match_the_dsh_catalog() {
    assert_eq!(
        schema::RENDER_DESCRIPTION,
        "Render document pages, slides, or worksheet areas as images you can view."
    );
    assert_eq!(
        schema::CONVERT_DESCRIPTION,
        "Convert a document to another format. Return a temporary file to copy to its destination with the shell."
    );
    assert_eq!(
        schema::RECALCULATE_DESCRIPTION,
        "Recalculate spreadsheet formulas. Return a temporary workbook to copy to its destination with the shell."
    );
    assert_eq!(schema::render_parameters()["required"], json!(["input"]));
    assert_eq!(
        schema::convert_parameters()["properties"]["format"]["enum"][0],
        json!("pdf")
    );
    assert_eq!(
        schema::recalculate_parameters()["properties"]["format"]["enum"],
        json!(["xlsx", "ods"])
    );
    assert_eq!(
        schema::render_output_schema()["properties"]["operation"]["const"],
        json!("render")
    );
    let _ = BodyError::office("X", "y");
}

#[test]
fn render_rejects_malformed_provider_results() {
    let backend = FakeBackend::new();
    with_file(&backend, "/ws/a.pdf");
    backend.state().office.push(Ok(json!({})));
    let error = execute_render(
        &backend,
        &Config::default(),
        &call_frame(&json!({ "input": "a.pdf" })),
    )
    .expect_err("missing render fields");
    assert_eq!(error.code.as_deref(), Some("OFFICE_INVALID_OUTPUT"));

    let backend = FakeBackend::new();
    with_file(&backend, "/ws/a.pdf");
    backend.state().office.push(Ok(json!({
        "images": [],
        "pageCount": 1,
        "dpi": 144,
        "missingFonts": [],
        "renderer": "bogus",
    })));
    let error = execute_render(
        &backend,
        &Config::default(),
        &call_frame(&json!({ "input": "a.pdf" })),
    )
    .expect_err("invalid renderer");
    assert_eq!(error.code.as_deref(), Some("OFFICE_INVALID_OUTPUT"));
}

#[test]
fn convert_rejects_missing_output_directory_and_malformed_results() {
    let backend = FakeBackend::new();
    with_file(&backend, "/ws/report.docx");
    backend.state().root = Ok("root-session".to_owned());
    backend.state().output_directory = String::new();
    backend.state().office.push(Ok(json!({
        "path": "/host/office-out/out.pdf",
        "bytes": 42,
        "missingFonts": [],
    })));
    let error = execute_convert(
        &backend,
        &call_frame(&json!({ "input": "report.docx", "format": "pdf" })),
    )
    .expect_err("missing output directory");
    assert_eq!(error.code.as_deref(), Some("OFFICE_INVALID_OUTPUT"));

    let backend = FakeBackend::new();
    with_file(&backend, "/ws/report.docx");
    backend.state().root = Ok("root-session".to_owned());
    backend.state().office.push(Ok(json!({
        "path": "/host/office-out/out.pdf",
        "missingFonts": [],
    })));
    let error = execute_convert(
        &backend,
        &call_frame(&json!({ "input": "report.docx", "format": "pdf" })),
    )
    .expect_err("missing bytes");
    assert_eq!(error.code.as_deref(), Some("OFFICE_INVALID_OUTPUT"));
}
