//! The first-prompt provider core (the dsh
//! `session-title-first-prompt-llm` provider body 1:1).
//!
//! Owns the verbatim five-line system prompt, the JSON message framing,
//! the one-line parsing with emphasis stripping, and the stop-only
//! acceptance. The execution policy belongs to the shared library;
//! wording, length targets, reasoning selection, and output
//! interpretation belong here.

use fr_llm::generation::WireModelInfo;
use fr_session_title::normalize::normalize_session_title;
use fr_session_title_llm::{SessionTitleLlmResponse, TitleFinish, TitleLlmError};

use crate::prompt::system_prompt;

/// Validated immutable provider policy (the dsh `ResolvedConfig`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderConfig {
    /// Target word count for non-CJK titles.
    pub target_words: u64,
    /// Target character count for Chinese, Japanese, or Korean titles.
    pub target_cjk_characters: u64,
    /// The shared execution controls.
    pub execution: fr_session_title_llm::SessionTitleLlmConfig,
}

/// Validate one positive title-length target (the dsh `assertTarget`
/// diagnostic verbatim).
fn assert_target(name: &str, value: i64) -> Result<u64, String> {
    if value <= 0 {
        return Err(format!(
            "session-title-first-prompt-llm: {name} must be a positive integer"
        ));
    }
    u64::try_from(value).map_err(|_error| {
        format!("session-title-first-prompt-llm: {name} must be a positive integer")
    })
}

/// Validate the shared execution controls and this provider's title-length
/// targets (the dsh `resolveConfig`).
///
/// # Errors
///
/// Returns the dsh refusal for a non-positive target or any execution
/// control failure.
pub fn resolve_provider_config(value: &serde_json::Value) -> Result<ProviderConfig, String> {
    let Some(map) = value.as_object() else {
        return Err("session-title-first-prompt-llm: configuration is required".to_owned());
    };
    let read_target = |key: &str| -> Result<u64, String> {
        let raw = map
            .get(key)
            .and_then(serde_json::Value::as_i64)
            .ok_or_else(|| {
                format!("session-title-first-prompt-llm: {key} must be a positive integer")
            })?;
        assert_target(key, raw)
    };
    let target_words = read_target("target-words")?;
    let target_cjk_characters = read_target("target-cjk-characters")?;
    // The shared resolver owns its five keys only: strip this provider's
    // two targets before delegating (the dsh destructure-and-rest shape).
    let execution_map = serde_json::Value::Object(
        map.iter()
            .filter(|(key, _value)| *key != "target-words" && *key != "target-cjk-characters")
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect(),
    );
    let execution = fr_session_title_llm::resolve_session_title_llm_config(&execution_map)?;
    Ok(ProviderConfig {
        target_words,
        target_cjk_characters,
        execution,
    })
}

/// Select the route's least supported reasoning effort for a title call
/// (the dsh `selectReasoningEffort`: `model.reasoning?.efforts[0]?.id` —
/// the efforts ride least-to-greatest, so the floor is the head).
#[must_use]
pub fn select_reasoning_effort(model: &WireModelInfo) -> Option<fr_wire::ReasoningEffortId> {
    model
        .reasoning
        .as_ref()
        .and_then(|reasoning| reasoning.efforts.first())
        .map(|effort| effort.id.clone())
}

/// The verbatim system instruction with this provider's title-length
/// targets interpolated (the dsh `systemPrompt(config)`).
#[must_use]
pub fn system_prompt_for(config: &ProviderConfig) -> String {
    system_prompt(config.target_words, config.target_cjk_characters)
}

/// Frame the selected messages as JSON so user text cannot break
/// structural delimiters (the dsh `frameMessages`).
#[must_use]
pub fn frame_messages(messages: &[fr_session_title::UserMessage]) -> String {
    let payload = serde_json::json!(messages);
    format!("Generate the session title from this JSON array of human messages:\n{payload}")
}

/// Take the title from model output: the first non-empty line, without
/// asterisk emphasis that wraps that whole line (the dsh
/// `EMPHASIS_WRAPPER` + `titleFromOutput`).
///
/// Models that disregard the one-line instruction put the title first
/// and commentary after it.
#[must_use]
pub fn title_from_output(text: &str) -> String {
    let line = text
        .split(['\r', '\n'])
        .map(str::trim)
        .find(|item| !item.is_empty())
        .unwrap_or_default();
    strip_emphasis(line)
}

/// Asterisk emphasis wrapping a whole line, such as `**Title**` (the dsh
/// `/^(?<marker>\*{1,3})(?<inner>\S(?:.*\S)?)\k<marker>$/u`): the inner
/// text is non-space at both ends, and an inner marker keeps emphasis
/// inside a longer line.
fn strip_emphasis(line: &str) -> String {
    let bytes = line.as_bytes();
    let mut marker_len = 0usize;
    while marker_len < 3 && bytes.get(marker_len) == Some(&b'*') {
        marker_len += 1;
    }
    if marker_len == 0 || line.len() < marker_len * 2 {
        return line.to_owned();
    }
    let tail_matches = line.ends_with(&line[..marker_len])
        && line.len() > marker_len * 2
        && bytes.get(line.len() - marker_len - 1) != Some(&b'\\');
    if !tail_matches {
        return line.to_owned();
    }
    let inner = &line[marker_len..line.len() - marker_len];
    let trimmed = inner.trim_matches(|c: char| c.is_whitespace());
    // \S(?:.*\S)?: the inner must start and end non-whitespace and keep
    // its interior; a full trim-equal match plus the inner-marker check.
    if trimmed != inner || inner.is_empty() || inner.contains(&line[..marker_len]) {
        return line.to_owned();
    }
    inner.to_owned()
}

/// Reject terminal tool-call or max-token outcomes and derive one
/// non-empty title from the text blocks (the dsh `titleFromResponse`;
/// diagnostics verbatim).
///
/// # Errors
///
/// Returns the dsh refusal for a tool-call finish, a max-tokens finish,
/// a tool-call block in the output, or empty text.
pub fn title_from_response(
    response: &SessionTitleLlmResponse,
    max_bytes: i64,
) -> Result<String, TitleLlmError> {
    match response.finish {
        TitleFinish::Stop => {}
        TitleFinish::ToolCalls => {
            return Err(TitleLlmError {
                message: "session-title-llm: title output must contain text only".to_owned(),
                code: None,
            });
        }
        TitleFinish::MaxTokens => {
            return Err(TitleLlmError {
                message: "session-title-llm: title output reached maxOutputTokens".to_owned(),
                code: None,
            });
        }
    }
    if response.blocks.iter().any(|block| {
        matches!(
            block,
            fr_wire::ContentBlock::Known(fr_wire::KnownContentBlock::ToolCall { .. })
        )
    }) {
        return Err(TitleLlmError {
            message: "session-title-llm: title output must contain text only".to_owned(),
            code: None,
        });
    }
    let mut text = String::new();
    for block in &response.blocks {
        if let fr_wire::ContentBlock::Known(fr_wire::KnownContentBlock::Text { text: part }) = block
        {
            if !text.is_empty() {
                text.push(' ');
            }
            text.push_str(part);
        }
    }
    let parsed = title_from_output(&text);
    let title = normalize_session_title(&parsed, max_bytes).map_err(|message| TitleLlmError {
        message,
        code: None,
    })?;
    if title.is_empty() {
        return Err(TitleLlmError {
            message: "session-title-llm: title model produced no text".to_owned(),
            code: None,
        });
    }
    Ok(title)
}

#[cfg(test)]
mod tests {
    use super::*;
    use fr_wire::{ContentBlock, KnownContentBlock};

    fn response(blocks: Vec<ContentBlock>, finish: TitleFinish) -> SessionTitleLlmResponse {
        SessionTitleLlmResponse {
            blocks,
            finish,
            model: fr_session_title_llm::SessionTitleModelIdentity {
                provider: "p".to_owned(),
                model: "m".to_owned(),
            },
        }
    }

    fn text_block(text: &str) -> ContentBlock {
        ContentBlock::Known(KnownContentBlock::Text {
            text: text.to_owned(),
        })
    }

    fn tool_call_block() -> ContentBlock {
        ContentBlock::Known(KnownContentBlock::ToolCall {
            id: fr_wire::ToolCallId::new("call-1"),
            name: "bash".to_owned(),
            arguments: "{}".to_owned(),
        })
    }

    // The parsing cases: the first non-empty line wins over later
    // commentary, CRLF splits, whole-line emphasis strips at one to three
    // markers, an inner marker or inner whitespace keeps the line, and a
    // reply without text or with a tool call refuses verbatim.
    #[test]
    fn title_output_parses_and_gates_the_model_reply() {
        assert_eq!(title_from_output("Fix the login bug"), "Fix the login bug");
        assert_eq!(
            title_from_output("  Fix the login bug\n\nHere is why it matters."),
            "Fix the login bug"
        );
        assert_eq!(
            title_from_output("  \r\nFix the login bug"),
            "Fix the login bug"
        );
        assert_eq!(title_from_output("**Bold title**"), "Bold title");
        assert_eq!(title_from_output("*Quiet title*"), "Quiet title");
        assert_eq!(title_from_output("***Loud title***"), "Loud title");
        // An inner marker or leading/trailing inner whitespace keeps the
        // whole line verbatim (the dsh regex inner shape).
        assert_eq!(title_from_output("*a*b*"), "*a*b*");
        assert_eq!(title_from_output("** a **"), "** a **");
        assert_eq!(title_from_output("   "), "");
        // Reasoning-only streams produce no text block.
        let error = title_from_response(&response(Vec::new(), TitleFinish::Stop), i64::MAX)
            .expect_err("no text");
        assert_eq!(
            error.message,
            "session-title-llm: title model produced no text"
        );
        // A tool-call block among the text refuses even on a stop finish.
        let error = title_from_response(
            &response(vec![tool_call_block(), text_block("T")], TitleFinish::Stop),
            i64::MAX,
        )
        .expect_err("tool call");
        assert_eq!(
            error.message,
            "session-title-llm: title output must contain text only"
        );
        // Multiple text blocks join with a space and parse to one line.
        let title = title_from_response(
            &response(
                vec![text_block("Fix"), text_block("the bug")],
                TitleFinish::Stop,
            ),
            i64::MAX,
        )
        .expect("joins");
        assert_eq!(title, "Fix the bug");
    }

    // Only natural stops pass: tool-call and max-token finishes refuse
    // with the dsh diagnostics verbatim.
    #[test]
    fn title_response_refuses_tool_calls_and_max_tokens() {
        let error = title_from_response(
            &response(vec![text_block("T")], TitleFinish::ToolCalls),
            i64::MAX,
        )
        .expect_err("tool calls");
        assert_eq!(
            error.message,
            "session-title-llm: title output must contain text only"
        );
        let error = title_from_response(
            &response(vec![text_block("T")], TitleFinish::MaxTokens),
            i64::MAX,
        )
        .expect_err("max tokens");
        assert_eq!(
            error.message,
            "session-title-llm: title output reached maxOutputTokens"
        );
    }

    // The reasoning selection takes the route's floor effort (the efforts
    // ride least-to-greatest); a model without efforts keeps the default.
    #[test]
    fn select_reasoning_effort_takes_the_floor() {
        let model: WireModelInfo = serde_json::from_value(serde_json::json!({
            "provider": "p",
            "id": "m",
            "name": "Model M",
            "reasoning": { "efforts": [
                { "id": "low", "name": "Low" },
                { "id": "high", "name": "High" },
            ]},
        }))
        .expect("model info");
        assert_eq!(
            select_reasoning_effort(&model),
            Some(fr_wire::ReasoningEffortId::new("low"))
        );
        let plain: WireModelInfo = serde_json::from_value(serde_json::json!({
            "provider": "p",
            "id": "m",
            "name": "Model M",
        }))
        .expect("model info");
        assert_eq!(select_reasoning_effort(&plain), None);
    }

    // The five system-prompt lines are the dsh source verbatim with the
    // length targets interpolated (the extracted constants are the only
    // source; this pin catches any drift in either).
    #[test]
    fn system_prompt_is_the_verbatim_five_lines() {
        let config = ProviderConfig {
            target_words: 5,
            target_cjk_characters: 10,
            execution: fr_session_title_llm::SessionTitleLlmConfig {
                max_input_bytes: 4096,
                max_output_tokens: 4096,
                timeout_ms: 60_000,
                provider: None,
                model: None,
            },
        };
        assert_eq!(
            system_prompt_for(&config),
            "Create a concise title for an AI coding-assistant session from the supplied human messages.\n\
             Return only the title on one line, **in plain text of natural language**, with no quotes, prefix, explanation, Markdown, XML, or terminal control codes. No code is allowed.\n\
             Use the language of the messages.\n\
             Aim for about 5 words in non-CJK languages or 10 CJK characters.\n\
             If the messages give little to name, still return a short best-effort title, such as Greeting, instead of explaining."
        );
    }

    // The provider config validates its two positive targets and shares
    // the execution controls (their diagnostics surface verbatim).
    #[test]
    fn resolve_provider_config_validates_targets() {
        assert_eq!(
            resolve_provider_config(&serde_json::json!(3)),
            Err("session-title-first-prompt-llm: configuration is required".to_owned())
        );
        assert_eq!(
            resolve_provider_config(&serde_json::json!({
                "target-words": 0,
                "target-cjk-characters": 10,
                "max-input-bytes": 4096,
                "max-output-tokens": 4096,
                "timeout-ms": 60000,
            })),
            Err(
                "session-title-first-prompt-llm: target-words must be a positive integer"
                    .to_owned()
            )
        );
        assert_eq!(
            resolve_provider_config(&serde_json::json!({
                "target-words": 5,
                "target-cjk-characters": 10,
                "max-input-bytes": 4096,
                "max-output-tokens": 4096,
                "timeout-ms": 60000,
                "unknown": true,
            })),
            Err("session-title-llm: unknown config key \"unknown\"".to_owned())
        );
        let resolved = resolve_provider_config(&serde_json::json!({
            "target-words": 5,
            "target-cjk-characters": 10,
            "max-input-bytes": 4096,
            "max-output-tokens": 4096,
            "timeout-ms": 60000,
        }))
        .expect("resolves");
        assert_eq!(resolved.target_words, 5);
        assert_eq!(resolved.target_cjk_characters, 10);
        assert_eq!(resolved.execution.timeout_ms, 60_000);
    }
}
