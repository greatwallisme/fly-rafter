// Rust guideline compliant 2026-11-07
//! The `tools:sdk` declaration generation (dsh `tools/src/ts-types.ts`
//! 1:1): the pure projection from registered tool schemas to the
//! TypeScript SDK text the model programs against.
//!
//! Sibling of the registry-side JSON-Schema validator: schemas crossing
//! here were asserted against the supported subset at registration, so
//! the declaration gate (`assert_declarable`) is deliberately the
//! compact accept-everything-the-registry-accepts check; anything
//! outside the renderable subset degrades to `unknown`, never throws
//! (the dsh `jsonSchemaToTs` catch contract).

use serde_json::Value;

/// One tool's declaration input (the `listed_tools` enumeration face).
#[expect(
    clippy::derive_partial_eq_without_eq,
    reason = "the parameters/output serde_json::Value fields embed f64, so Eq is not derivable"
)]
#[derive(Debug, Clone, PartialEq)]
pub struct DeclaredTool {
    /// Tool name.
    pub name: String,
    /// Model-facing description (the `JSDoc` source).
    pub description: String,
    /// Raw JSON Schema parameters object.
    pub parameters: Value,
    /// The canonical output JSON Schema, when the definition carries one.
    pub output: Option<Value>,
}

/// Whether one name is a bare TS identifier (the dsh `IDENTIFIER`
/// character class: ASCII letters, digits, `_`, `$`; non-leading
/// digit).
#[must_use]
fn is_identifier(name: &str) -> bool {
    let mut chars = name.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    let first_ok = first.is_ascii_alphabetic() || first == '_' || first == '$';
    first_ok
        && name
            .chars()
            .all(|ch| ch.is_ascii_alphanumeric() || ch == '_' || ch == '$')
}

/// Renders one object key: bare when it is a valid identifier, quoted
/// otherwise (every name stays reachable, no aliasing).
#[must_use]
fn render_key(name: &str) -> String {
    if is_identifier(name) {
        name.to_owned()
    } else {
        serde_json::to_string(name).unwrap_or_else(|_| "\"\"".to_owned())
    }
}

/// One `indent`-deep line prefix (two spaces per level).
#[must_use]
fn pad(indent: usize) -> String {
    "  ".repeat(indent)
}

/// A one-line `JSDoc` block for one description, or no lines when
/// there is none (prose collapsed to one line, comment closers escaped).
#[must_use]
fn doc_lines(description: &str, indent: usize) -> Vec<String> {
    if description.is_empty() {
        return Vec::new();
    }
    let collapsed = description.split_whitespace().collect::<Vec<_>>().join(" ");
    vec![format!(
        "{}/** {} */",
        pad(indent),
        collapsed.replace("*/", "*\\/")
    )]
}

/// Whether one value is a JSON scalar (the dsh `JsonSchemaScalar`).
#[must_use]
fn is_scalar(value: &Value) -> bool {
    value.is_null() || value.is_boolean() || value.is_number() || value.is_string()
}

/// Whether one schema node stays inside the renderable subset (the
/// compact gate: the registry assertion is the authority; this check
/// only keeps hostile shapes from reaching the renderer, and accepts
/// everything the registry already asserts).
fn assert_declarable(node: &Value, depth: usize) -> bool {
    if depth > 32 {
        return false;
    }
    let Some(record) = node.as_object() else {
        return false;
    };
    for (key, value) in record {
        match key.as_str() {
            "type" => {
                if !value.as_str().is_some_and(|word| {
                    matches!(
                        word,
                        "string" | "number" | "integer" | "boolean" | "null" | "array" | "object"
                    )
                }) {
                    return false;
                }
            }
            "description" => {
                if !value.is_string() {
                    return false;
                }
            }
            "required" => {
                if !value
                    .as_array()
                    .is_some_and(|names| names.iter().all(serde_json::Value::is_string))
                {
                    return false;
                }
            }
            "properties" => {
                let Some(properties) = value.as_object() else {
                    return false;
                };
                if !properties
                    .values()
                    .all(|child| assert_declarable(child, depth + 1))
                {
                    return false;
                }
            }
            "items" | "additionalProperties" => {
                if !(value.is_boolean() || assert_declarable(value, depth + 1)) {
                    return false;
                }
            }
            "oneOf" => {
                let Some(options) = value.as_array() else {
                    return false;
                };
                if options.is_empty()
                    || !options
                        .iter()
                        .all(|child| assert_declarable(child, depth + 1))
                {
                    return false;
                }
            }
            "const" => {
                if !is_scalar(value) {
                    return false;
                }
            }
            "enum" => {
                if !value
                    .as_array()
                    .is_some_and(|variants| variants.iter().all(is_scalar))
                {
                    return false;
                }
            }
            _ => return false,
        }
    }
    true
}

/// Renders one validated scalar `const`/`enum`, falling back to the
/// broad type (the dsh `renderConstrainedScalar`).
#[must_use]
fn render_constrained_scalar(node: &serde_json::Map<String, Value>, r#type: &str) -> String {
    let broad = if r#type == "integer" {
        "number"
    } else {
        r#type
    };
    if let Some(constrained) = node.get("const") {
        return serde_json::to_string(constrained).unwrap_or_default();
    }
    if let Some(variants) = node.get("enum").and_then(Value::as_array) {
        return variants
            .iter()
            .map(|variant| serde_json::to_string(variant).unwrap_or_default())
            .collect::<Vec<_>>()
            .join(" | ");
    }
    broad.to_owned()
}

/// A composable type document that flattens without recursive string
/// concatenation (the dsh `TypeDocument`).
#[derive(Debug, Default)]
struct TypeDocument {
    /// The parts in emission order.
    parts: Vec<DocPart>,
    /// Whether any part carries a union or intersection at its top
    /// level (the array-parenthesization rule reads this).
    contains_union_or_intersection: bool,
}

/// One document part: literal text or a nested document.
#[derive(Debug)]
enum DocPart {
    /// Literal text.
    Text(String),
    /// A nested document.
    Document(TypeDocument),
}

impl TypeDocument {
    /// Builds one document from captured parts, computing the
    /// union/intersection flag (the dsh `typeDocumentFrom`).
    fn from_parts(parts: Vec<DocPart>) -> Self {
        let flagged = parts.iter().any(|part| match part {
            DocPart::Text(text) => text.contains('|') || text.contains('&'),
            DocPart::Document(document) => document.contains_union_or_intersection,
        });
        Self {
            parts,
            contains_union_or_intersection: flagged,
        }
    }

    /// Flattens the document with an explicit work stack (the dsh
    /// `flattenTypeDocument`).
    fn flatten(&self) -> String {
        let mut chunks: Vec<String> = Vec::new();
        let mut tasks: Vec<&DocPart> = self.parts.iter().rev().collect();
        while let Some(task) = tasks.pop() {
            match task {
                DocPart::Text(text) => chunks.push(text.clone()),
                DocPart::Document(document) => {
                    tasks.extend(document.parts.iter().rev());
                }
            }
        }
        chunks.concat()
    }
}

/// One explicit frame of the stack-safe schema renderer (the dsh
/// `SchemaRenderFrame`).
struct SchemaRenderFrame<'a> {
    /// The node under render.
    node: &'a Value,
    /// The indentation level.
    indent: usize,
    /// The frame phase.
    phase: FramePhase,
    /// The child nodes for the children phase (oneOf/array/object).
    children: Vec<&'a Value>,
    /// The object entries in declaration order (object frames).
    entries: Vec<(&'a str, &'a Value)>,
    /// The aggregated child documents.
    child_documents: Vec<TypeDocument>,
}

/// The two renderer frame phases.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum FramePhase {
    /// Decide the node shape and either finish or schedule children.
    Start,
    /// Aggregate the child documents into the finished document.
    Children,
}

/// Pops the top frame after the caller produced its document, routing
/// it to the parent aggregation or the root.
fn finish_with(
    frames: &mut Vec<SchemaRenderFrame<'_>>,
    root: &mut Option<TypeDocument>,
    document: TypeDocument,
) {
    frames.pop();
    if let Some(parent) = frames.last_mut() {
        parent.child_documents.push(document);
    } else {
        *root = Some(document);
    }
}

/// Renders one declarable schema node (the dsh
/// `renderSupportedSchema`; frames keep the traversal iterative, so
/// hostile depth cannot grow the call stack).
/// Aggregates one children-phase frame into its document (the
/// oneOf union, the array wrap, or the object body).
fn finish_children_frame(frames: &mut Vec<SchemaRenderFrame<'_>>, root: &mut Option<TypeDocument>) {
    let Some(frame) = frames.last_mut() else {
        return;
    };
    if frame.child_documents.len() < frame.children.len() {
        let index = frame.child_documents.len();
        let child = frame.children[index];
        let child_indent = if frame.entries.is_empty() {
            frame.indent
        } else {
            frame.indent + 1
        };
        frames.push(SchemaRenderFrame {
            node: child,
            indent: child_indent,
            phase: FramePhase::Start,
            children: Vec::new(),
            entries: Vec::new(),
            child_documents: Vec::new(),
        });
        return;
    }
    if frame.node.get("oneOf").is_some() {
        let mut parts: Vec<DocPart> = Vec::new();
        let documents = std::mem::take(&mut frame.child_documents);
        for (index, child) in documents.into_iter().enumerate() {
            if index > 0 {
                parts.push(DocPart::Text(" | ".to_owned()));
            }
            parts.push(DocPart::Document(child));
        }
        finish_with(frames, root, TypeDocument::from_parts(parts));
        return;
    }
    let kind = frame
        .node
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if kind == "array" {
        let mut documents = std::mem::take(&mut frame.child_documents);
        let child = documents.remove(0);
        let parts = if child.contains_union_or_intersection {
            vec![
                DocPart::Text("(".to_owned()),
                DocPart::Document(child),
                DocPart::Text(")[]".to_owned()),
            ]
        } else {
            vec![DocPart::Document(child), DocPart::Text("[]".to_owned())]
        };
        finish_with(frames, root, TypeDocument::from_parts(parts));
        return;
    }
    // The object frame.
    let required: Vec<&str> = frame
        .node
        .get("required")
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    let entries = std::mem::take(&mut frame.entries);
    let mut documents = std::mem::take(&mut frame.child_documents);
    let frame_indent = frame.indent;
    let additional_closed = frame.node.get("additionalProperties") == Some(&Value::Bool(false));
    let mut parts: Vec<DocPart> = vec![DocPart::Text("{".to_owned())];
    for (name, property) in &entries {
        let description = property
            .get("description")
            .and_then(Value::as_str)
            .unwrap_or_default();
        for line in doc_lines(description, frame_indent + 1) {
            parts.push(DocPart::Text(format!("\n{line}")));
        }
        let marker = if required.contains(name) { "" } else { "?" };
        let child = documents.remove(0);
        parts.push(DocPart::Text(format!(
            "\n{}{}{marker}: ",
            pad(frame_indent + 1),
            render_key(name)
        )));
        parts.push(DocPart::Document(child));
        parts.push(DocPart::Text(";".to_owned()));
    }
    parts.push(DocPart::Text(format!("\n{}}}", pad(frame_indent))));
    let declared = TypeDocument::from_parts(parts);
    finish_with(
        frames,
        root,
        if additional_closed {
            declared
        } else {
            TypeDocument::from_parts(vec![
                DocPart::Document(declared),
                DocPart::Text(" & Record<string, JsonValue>".to_owned()),
            ])
        },
    );
}

/// Renders one declarable schema node (the dsh
/// `renderSupportedSchema`; frames keep the traversal iterative, so
/// hostile depth cannot grow the call stack).
fn render_supported_schema(schema: &Value, indent: usize) -> TypeDocument {
    let mut frames: Vec<SchemaRenderFrame> = vec![SchemaRenderFrame {
        node: schema,
        indent,
        phase: FramePhase::Start,
        children: Vec::new(),
        entries: Vec::new(),
        child_documents: Vec::new(),
    }];
    let mut root: Option<TypeDocument> = None;
    while let Some(frame) = frames.last_mut() {
        if frame.phase == FramePhase::Children {
            finish_children_frame(&mut frames, &mut root);
            continue;
        }

        // The start phase: decide the node shape.
        let node = frame.node;
        if node.get("oneOf").is_some() {
            frame.children = node
                .get("oneOf")
                .and_then(Value::as_array)
                .map(|list| list.iter().collect::<Vec<_>>())
                .unwrap_or_default();
            frame.phase = FramePhase::Children;
            continue;
        }
        let Some(kind) = node.get("type").and_then(Value::as_str) else {
            finish_with(
                &mut frames,
                &mut root,
                TypeDocument::from_parts(vec![DocPart::Text("JsonValue".to_owned())]),
            );
            continue;
        };
        match kind {
            "string" | "number" | "integer" | "boolean" | "null" => {
                let record = node
                    .as_object()
                    .map_or_else(serde_json::Map::new, Clone::clone);
                let text = render_constrained_scalar(&record, kind);
                finish_with(
                    &mut frames,
                    &mut root,
                    TypeDocument::from_parts(vec![DocPart::Text(text)]),
                );
            }
            "array" => {
                if node.get("items").is_none() {
                    finish_with(
                        &mut frames,
                        &mut root,
                        TypeDocument::from_parts(vec![DocPart::Text("JsonValue[]".to_owned())]),
                    );
                } else {
                    frame.children = vec![node.get("items").unwrap_or(&Value::Null)];
                    frame.phase = FramePhase::Children;
                }
            }
            "object" => {
                let properties: Vec<(&str, &Value)> = node
                    .get("properties")
                    .and_then(Value::as_object)
                    .map(|record| {
                        record
                            .iter()
                            .map(|(name, child)| (name.as_str(), child))
                            .collect()
                    })
                    .unwrap_or_default();
                if properties.is_empty() {
                    let open = node.get("additionalProperties") != Some(&Value::Bool(false));
                    finish_with(
                        &mut frames,
                        &mut root,
                        TypeDocument::from_parts(vec![DocPart::Text(if open {
                            "Record<string, JsonValue>".to_owned()
                        } else {
                            "Record<string, never>".to_owned()
                        })]),
                    );
                } else {
                    frame.children = properties.iter().map(|(_, child)| *child).collect();
                    frame.entries = properties;
                    frame.phase = FramePhase::Children;
                }
            }
            _ => finish_with(
                &mut frames,
                &mut root,
                TypeDocument::from_parts(vec![DocPart::Text("unknown".to_owned())]),
            ),
        }
    }
    root.unwrap_or_default()
}

/// Maps one JSON-Schema node to a TypeScript type literal; hostile or
/// unsupported inputs degrade to `unknown` without throwing (the dsh
/// `jsonSchemaToTs`).
#[must_use]
pub fn json_schema_to_ts(schema: &Value, indent: usize) -> String {
    if !assert_declarable(schema, 0) {
        return "unknown".to_owned();
    }
    render_supported_schema(schema, indent).flatten()
}

/// The program syntax flavor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProgramFormat {
    /// The async-function-body flavor (fr workflow extension).
    FunctionBody,
    /// The scoped-REPL flavor (the Node runtime syntax).
    ScopedRepl,
}

/// Collapses whitespace runs into single spaces and trims.
#[must_use]
fn collapse_prose(text: &str) -> String {
    text.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Renders the argument and call instructions for the selected syntax
/// (the dsh `renderSdkInstructions`).
#[must_use]
fn render_sdk_instructions(program_format: ProgramFormat) -> String {
    let program_description = match program_format {
        ProgramFormat::FunctionBody => {
            "the body of an async TypeScript function (erasable syntax only — no `enum` or namespaces; type annotations are advisory, the code runs type-stripped)"
        }
        ProgramFormat::ScopedRepl => "the program to execute",
    };
    format!(
        "## Writing code for run_code\n\n`run_code` takes two required arguments: `code`, {program_description}, and `description`, a short summary of what the program does. The declarations below are SDK bindings for this program. A declaration does not make its name a directly callable tool; only names supplied as separate tool schemas may be called directly."
    )
}

/// Renders the tool execution and output instructions (the dsh
/// `renderSdkProgramInstructions`).
#[must_use]
fn render_sdk_program_instructions() -> String {
    "Inside the program:\n\n- Call tools as `await tools.name(args)` — quoted access for exotic names: `tools[\"my-tool\"](args)`. Every call resolves to its declared value, which may be an Image. Tool arguments must be lossless JSON.\n- A FAILED tool call rejects with `ToolCallError`, whose `toolName` identifies the failed tool and whose `message` is human-readable — `try/catch` it to handle and continue.\n- Independent read-only calls MAY overlap under `Promise.all` (safe calls run concurrently; mutating calls run alone, in submission order). Sequence dependent work with `await`.\n- Show selected values and images with `inspect(...values)`; every other intermediate result stays out of the conversation, so extract just what you need.\n- Inspecting a tool result directly shows the text that tool call returns; for example, `inspect(await tools.read({ file_path: 'README.md' }))` prints its line-numbered content.\n\nProgram-only SDK bindings:".to_owned()
}

/// Whether one string schema accepts the literal used by the bash
/// example (the dsh `acceptsExampleString`).
#[must_use]
fn accepts_example_string(schema: Option<&Value>, value: &str) -> bool {
    let Some(schema) = schema else {
        return false;
    };
    if schema.get("type").and_then(Value::as_str) != Some("string") {
        return false;
    }
    if let Some(constrained) = schema.get("const")
        && constrained.as_str() != Some(value)
    {
        return false;
    }
    if let Some(variants) = schema.get("enum").and_then(Value::as_array)
        && !variants
            .iter()
            .any(|variant| variant.as_str() == Some(value))
    {
        return false;
    }
    true
}

/// Renders the bash example only when its literal arguments satisfy the
/// current parameter schema (the dsh `renderBashExample`).
#[must_use]
fn render_bash_example(schemas: &[&DeclaredTool]) -> String {
    let Some(bash) = schemas.iter().find(|tool| tool.name == "bash") else {
        return String::new();
    };
    let Some(parameters) = bash.parameters.as_object() else {
        return String::new();
    };
    if parameters.get("type").and_then(Value::as_str) != Some("object") {
        return String::new();
    }
    let required: Vec<&str> = parameters
        .get("required")
        .and_then(Value::as_array)
        .map(|names| names.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    if required
        .iter()
        .any(|name| *name != "command" && *name != "description")
    {
        return String::new();
    }
    let properties = parameters.get("properties").and_then(Value::as_object);
    if !accepts_example_string(properties.and_then(|record| record.get("command")), "pwd") {
        return String::new();
    }
    let needs_description = required.contains(&"description");
    if needs_description
        && !accepts_example_string(
            properties.and_then(|record| record.get("description")),
            "Show current directory",
        )
    {
        return String::new();
    }
    let description = if needs_description {
        "description: 'Show current directory', "
    } else {
        ""
    };
    let program = format!("inspect(await tools.bash({{ {description}command: 'pwd' }}))");
    format!(
        " When no separate `bash` schema is supplied, invoke a declared `bash` binding inside `run_code`:\n\n`run_code({{ code: \"{program}\", description: \"Show current directory\" }})`"
    )
}

/// Strips the canonical per-call escalation parameters from an inner tool's
/// object schema when the runtime confines execution (dsh
/// `omitSandboxParameters`).
#[must_use]
pub fn omit_sandbox_parameters(parameters: &Value) -> Value {
    let Some(object) = parameters.as_object() else {
        return parameters.clone();
    };
    if object.get("type").and_then(Value::as_str) != Some("object") {
        return parameters.clone();
    }
    let Some(properties) = object.get("properties").and_then(Value::as_object) else {
        return parameters.clone();
    };
    let pairs = [
        (
            "The narrowest wider sandbox mode for a one-shot retry of the exact command the sandbox just denied; the retry asks the user for approval.",
            "Required with sandbox_permissions: one sentence for the user explaining why this exact command needs the wider access. Use the language of the user’s current request.",
        ),
        (
            "The narrowest wider sandbox mode for a one-shot retry of the exact operation the sandbox just denied; the retry asks the user for approval.",
            "Required with sandbox_permissions: one sentence for the user explaining why this exact file operation needs the wider access. Use the language of the user’s current request.",
        ),
        (
            "Wider sandbox mode for this complete program execution; requires justification and approval.",
            "Reason this complete program needs wider access, shown to the user for approval. Use the language of the user’s current request.",
        ),
    ];
    let matches_pair = pairs.iter().any(|(permissions, justification)| {
        let expected_permissions = serde_json::json!({
            "type": "string",
            "enum": ["workspace-write", "danger-full-access"],
            "description": permissions,
        });
        let expected_justification = serde_json::json!({
            "type": "string",
            "description": justification,
        });
        properties.get("sandbox_permissions") == Some(&expected_permissions)
            && properties.get("justification") == Some(&expected_justification)
    });
    if !matches_pair {
        return parameters.clone();
    }
    let mut next = object.clone();
    let mut next_properties = properties.clone();
    next_properties.remove("sandbox_permissions");
    next_properties.remove("justification");
    next.insert("properties".to_owned(), Value::Object(next_properties));
    if let Some(required) = object.get("required").and_then(Value::as_array) {
        let kept: Vec<Value> = required
            .iter()
            .filter(|name| {
                name.as_str() != Some("sandbox_permissions")
                    && name.as_str() != Some("justification")
            })
            .cloned()
            .collect();
        if kept.is_empty() {
            next.remove("required");
        } else {
            next.insert("required".to_owned(), Value::Array(kept));
        }
    }
    Value::Object(next)
}

/// Renders the complete `tools:sdk` section text (the dsh `renderToolsSdk`).
#[must_use]
pub fn render_tools_sdk(schemas: &[DeclaredTool], program_format: ProgramFormat) -> String {
    let mut sorted: Vec<&DeclaredTool> = schemas.iter().collect();
    sorted.sort_by(|left, right| left.name.cmp(&right.name));
    let preamble = [
        "type JsonValue = null | boolean | number | string | JsonValue[] | { [key: string]: JsonValue }".to_owned(),
        "declare class Image { private constructor(); readonly attachmentId: string; readonly path: string; readonly width: number; readonly height: number; }".to_owned(),
        "declare function inspect(...values: unknown[]): void;".to_owned(),
        [
            "declare class ToolCallError extends Error {",
            "  readonly name: \"ToolCallError\";",
            "  readonly toolName: string;",
            "}",
        ]
        .join("\n"),
    ]
    .join("\n\n");
    let tool_sections: Vec<String> = sorted
        .iter()
        .map(|schema| {
            let binding = if is_identifier(&schema.name) {
                format!("tools.{}", schema.name)
            } else {
                format!(
                    "tools[{}]",
                    serde_json::to_string(&schema.name).unwrap_or_default()
                )
            };
            let params = json_schema_to_ts(&schema.parameters, 0);
            let output = if schema.name == "read_image" {
                "Image".to_owned()
            } else {
                let rendered = schema.output.as_ref().map_or_else(
                    || "unknown".to_owned(),
                    |output| json_schema_to_ts(output, 0),
                );
                if schema.name == "cua" {
                    format!("Image | {rendered}")
                } else {
                    rendered
                }
            };
            let signature = format!("```ts\n{binding}: (args: {params}) => Promise<{output}>\n```");
            let heading = format!(
                "Available `run_code` tool `{}`:",
                collapse_prose(&schema.name).replace('`', "\\`")
            );
            let description = collapse_prose(&schema.description);
            let description = if description.starts_with('#') || description.starts_with("```") {
                format!("\\{description}")
            } else {
                description
            };
            if description.is_empty() {
                format!("{heading}\n{signature}")
            } else {
                format!("{heading}\n\n{description}\n{signature}")
            }
        })
        .collect();
    let instructions = render_sdk_instructions(program_format);
    let program_instructions = render_sdk_program_instructions();
    let example = render_bash_example(&sorted);
    let mut blocks = vec![format!("```ts\n{preamble}\n```")];
    blocks.extend(tool_sections);
    format!(
        "{instructions}{example}\n\n{program_instructions}\n\n{}",
        blocks.join("\n\n")
    )
}

/// The `tools:sdk` section body for one assembly.
#[must_use]
pub fn render_sdk_section(
    ptc_mode: bool,
    schemas: &[DeclaredTool],
    format: ProgramFormat,
) -> String {
    if !ptc_mode {
        return String::new();
    }
    let declared: Vec<DeclaredTool> = schemas
        .iter()
        .filter(|tool| tool.name != "run_code")
        .cloned()
        .collect();
    render_tools_sdk(&declared, format)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn tool(
        name: &str,
        description: &str,
        parameters: Value,
        output: Option<Value>,
    ) -> DeclaredTool {
        DeclaredTool {
            name: name.to_owned(),
            description: description.to_owned(),
            parameters,
            output,
        }
    }

    #[test]
    fn declarations_follow_normalization() {
        let tools = [
            tool(
                "zeta",
                "",
                json!({"type": "object", "properties": {"q": {"type": "string"}}, "required": ["q"]}),
                None,
            ),
            tool(
                "my-tool",
                "Multi\nline  docs */ closers\n\n present",
                json!({
                    "type": "object",
                    "properties": {
                        "count": {"type": "integer"},
                        "mode": {"type": "string", "enum": ["a", "b"]},
                        "fixed": {"type": "string", "const": "yes"},
                    },
                    "required": ["count"],
                }),
                Some(
                    json!({"type": "array", "items": {"oneOf": [{"type": "string"}, {"type": "number"}]}}),
                ),
            ),
            tool("hostile", "bad", json!({"type": "funky"}), None),
        ];
        let text = render_tools_sdk(&tools, ProgramFormat::ScopedRepl);

        let hostile_at = text
            .find("Available `run_code` tool `hostile`:")
            .expect("hostile");
        let my_at = text
            .find("Available `run_code` tool `my-tool`:")
            .expect("my-tool");
        let zeta_at = text
            .find("Available `run_code` tool `zeta`:")
            .expect("zeta");
        assert!(
            hostile_at < my_at && my_at < zeta_at,
            "lexicographic order: {text}"
        );

        assert!(text.contains("tools[\"my-tool\"]: (args: {"), "{text}");
        assert!(
            text.contains("Multi line docs */ closers present"),
            "{text}"
        );
        assert!(text.contains("count: number;"), "{text}");
        assert!(text.contains("mode?: \"a\" | \"b\";"), "{text}");
        assert!(text.contains("fixed?: \"yes\";"), "{text}");
        assert!(text.contains("} & Record<string, JsonValue>"), "{text}");
        assert!(text.contains("Promise<(string | number)[]>"), "{text}");
        assert!(
            text.contains("tools.hostile: (args: unknown) => Promise<unknown>"),
            "{text}"
        );

        assert!(text.contains("type JsonValue = null | boolean | number | string | JsonValue[] | { [key: string]: JsonValue }"));
        assert!(text.contains("declare class Image { private constructor();"));
        assert!(text.contains("declare function inspect(...values: unknown[]): void;"));
        assert!(text.contains("declare class ToolCallError extends Error {"));
    }

    #[test]
    fn sdk_section_covers_registry() {
        let tools = [
            tool(
                "bash",
                "Run a command",
                json!({"type": "object", "properties": {"command": {"type": "string"}}, "required": ["command"]}),
                None,
            ),
            tool(
                "read",
                "Read a file",
                json!({"type": "object", "properties": {"path": {"type": "string"}}, "required": ["path"]}),
                None,
            ),
            tool(
                "run_code",
                "the transport itself",
                json!({"type": "object"}),
                None,
            ),
        ];
        // Outside the ptc mode the section renders empty (an empty
        // section drops out of the assembled prompt).
        assert_eq!(
            render_sdk_section(false, &tools, ProgramFormat::FunctionBody),
            ""
        );
        // Inside the ptc mode every registered tool except run_code is
        // declared, and the bash example appears (its literal
        // arguments satisfy the default schema).
        let text = render_sdk_section(true, &tools, ProgramFormat::ScopedRepl);
        assert!(text.contains("tools.bash: (args:"), "{text}");
        assert!(text.contains("tools.read: (args:"), "{text}");
        assert!(
            !text.contains("tools.run_code:"),
            "the transport never declares itself: {text}"
        );
        assert!(
            text.contains("invoke a declared `bash` binding"),
            "the bash example renders: {text}"
        );
        assert!(text.contains("Program-only SDK bindings:"), "{text}");
        assert!(text.contains("the program to execute"), "{text}");
    }
}
