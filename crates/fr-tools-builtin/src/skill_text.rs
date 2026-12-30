// Rust guideline compliant 2026-12-30
//! Skill prose escaping and model-facing `<skill_content>` rendering
//! (dsh `@deepseek-ai/dsh-skill` helpers).

use crate::skill_runtime::SkillResourceBase;

/// Escapes model-facing prose embedded inside skill attribute values so
/// provider-supplied text cannot break out of the attribute (dsh
/// `escapeAttr`).
#[must_use]
pub fn escape_attr(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('"', "&quot;")
        .replace('<', "&lt;")
}

/// Escapes model-facing prose embedded inside skill markup so
/// provider-supplied text cannot open or close framing tags (dsh
/// `escapeText`).
#[must_use]
pub fn escape_text(value: &str) -> String {
    value
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
}

/// Renders the resource hint lines of one loaded skill (dsh
/// `renderResourceHint`): the four arms' texts are verbatim.
#[must_use]
fn render_resource_hint(provider: &str, base: Option<&SkillResourceBase>) -> Vec<String> {
    let Some(base) = base else {
        return vec![
            format!(
                "Resources for this skill are managed by provider \"{}\".",
                escape_text(provider)
            ),
            "Load referenced resources only as needed.".to_owned(),
        ];
    };
    match base {
        SkillResourceBase::Directory { path } => vec![
            format!("Base directory for this skill: {}", escape_text(path)),
            "Resolve relative paths mentioned by this skill against the base directory before \
using them. Load referenced resources only as needed."
                .to_owned(),
        ],
        SkillResourceBase::Url { url } => vec![
            format!("Base URL for this skill: {}", escape_text(url)),
            "Resolve relative URLs mentioned by this skill against the base URL before using \
them. Load referenced resources only as needed."
                .to_owned(),
        ],
        SkillResourceBase::Opaque { description } => vec![
            format!("Resources for this skill: {}", escape_text(description)),
            "Load referenced resources only as needed.".to_owned(),
        ],
    }
}

/// Renders one loaded skill for the model (dsh `renderSkillContent`).
///
/// The output is shared verbatim by the `skill` tool result and the
/// user-explicit invocation injection, so the model sees one canonical
/// `<skill_content>` shape on both paths. The name rides an escaped
/// attribute; the body is embedded verbatim (skills are trusted local
/// content, and user-supplied invocation text stays outside this
/// wrapper).
#[must_use]
pub fn render_skill_content(
    name: &str,
    provider: &str,
    resource_base: Option<&SkillResourceBase>,
    content: &str,
) -> String {
    let mut lines = vec![
        format!("<skill_content name=\"{}\">", escape_attr(name)),
        "<skill_resources>".to_owned(),
    ];
    lines.extend(render_resource_hint(provider, resource_base));
    lines.push("</skill_resources>".to_owned());
    lines.push(String::new());
    lines.push("<skill_instructions>".to_owned());
    lines.push(content.to_owned());
    lines.push("</skill_instructions>".to_owned());
    lines.push("</skill_content>".to_owned());
    lines.join("\n")
}
