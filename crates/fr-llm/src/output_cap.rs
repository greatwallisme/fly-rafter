//! Output cap fitting for an LLM request inside its model's context window
//! (dsh `packages/llm/llm/src/output-cap.ts` 1:1).
//!
//! The input is an estimate, so part of the room it leaves stays unused: a
//! quarter of the room, at most 32,768 tokens. The fixed-density heuristic
//! mirrors `fr-token-meter`'s `estimate.rs` (dsh ships the same heuristic
//! in both packages; a plugin cdylib cannot be linked here).

#![forbid(unsafe_code)]

use fr_wire::call_config::{FinishReason, FinishReasonKind};
use fr_wire::content::{ContentBlock, KnownContentBlock, RawObject};
use fr_wire::stream::{KnownStreamChunk, StreamChunk};
use serde::Serialize;

use crate::adapter::{GenerateOptions, RequestMessage};

/// Fixed text-density estimate used when pricing a request's input.
const CHARS_PER_TOKEN: u64 = 4;

/// Per-block structural overhead for JSON framing and type tags.
const BLOCK_OVERHEAD: u64 = 4;

/// Role-field framing overhead added to every priced message.
const ROLE_OVERHEAD: u64 = 4;

/// Largest part of the room held back for estimate error.
pub const MARGIN_TOKENS: u64 = 32_768;

/// The margin is one part in this many of the room, up to
/// [`MARGIN_TOKENS`].
pub const MARGIN_ROOM_SHARE: u64 = 4;

/// Smallest output cap a request is lowered to.
pub const MIN_REQUEST_TOKENS: u64 = 1_024;

/// The JS `.length` of one string: UTF-16 code-unit count.
#[must_use]
fn utf16_len(text: &str) -> u64 {
    u64::try_from(text.chars().map(char::len_utf16).sum::<usize>()).unwrap_or(u64::MAX)
}

/// `Math.ceil(length / 4)` over the UTF-16 length.
const fn ceil_div_4(length: u64) -> u64 {
    length.div_ceil(CHARS_PER_TOKEN)
}

/// The UTF-16 length of one value's compact JSON (the dsh
/// `JSON.stringify(value).length` term).
fn json_utf16_len<T: Serialize + ?Sized>(value: &T) -> u64 {
    utf16_len(&serde_json::to_string(value).unwrap_or_default())
}

/// Price content blocks under the fixed density heuristic (dsh
/// `estimateContent`).
#[must_use]
fn estimate_content(blocks: &[ContentBlock]) -> u64 {
    let mut tokens = 0u64;
    for block in blocks {
        tokens = tokens.saturating_add(match block {
            ContentBlock::Known(
                KnownContentBlock::Text { text } | KnownContentBlock::Reasoning { text },
            ) => ceil_div_4(utf16_len(text)).saturating_add(BLOCK_OVERHEAD),
            ContentBlock::Known(KnownContentBlock::ToolCall {
                name, arguments, ..
            }) => ceil_div_4(utf16_len(name))
                .saturating_add(ceil_div_4(utf16_len(arguments)))
                .saturating_add(BLOCK_OVERHEAD),
            ContentBlock::Known(KnownContentBlock::Image {
                attachment,
                offloaded: Some(_),
            }) => {
                // The reference prices the block minus the offloaded mark
                // (the dsh rest-destructure removal).
                let reference = KnownContentBlock::Image {
                    attachment: attachment.clone(),
                    offloaded: None,
                };
                BLOCK_OVERHEAD.saturating_add(ceil_div_4(json_utf16_len(&reference)))
            }
            other => BLOCK_OVERHEAD.saturating_add(ceil_div_4(json_utf16_len(other))),
        });
    }
    tokens
}

/// Price a system-role message as plain text with blank-line separators and
/// role framing (dsh `estimateSystemMessage`); 0 for empty content.
#[must_use]
fn estimate_system_message(content: &[ContentBlock]) -> u64 {
    let mut characters = 0u64;
    for block in content {
        // Only a plain text block is trimmed; any other block prices as
        // its JSON text (dsh `JSON.stringify(block)`).
        let text = match block {
            ContentBlock::Known(KnownContentBlock::Text { text }) => text.trim().to_owned(),
            other => serde_json::to_string(other).unwrap_or_default(),
        };
        if text.is_empty() {
            continue;
        }
        if characters > 0 {
            characters = characters.saturating_add(2);
        }
        characters = characters.saturating_add(utf16_len(&text));
    }
    if characters == 0 {
        return 0;
    }
    ceil_div_4(characters).saturating_add(ROLE_OVERHEAD)
}

/// The `content` array of a raw (unknown-shape) message, priced verbatim.
fn content_of_raw(raw: &RawObject) -> Vec<ContentBlock> {
    raw.get("content")
        .cloned()
        .and_then(|value| serde_json::from_value::<Vec<ContentBlock>>(value).ok())
        .unwrap_or_default()
}

/// Heuristically estimate the input tokens of a request from its system
/// prompt, messages, and tool schemas (dsh `estimateRequestInputTokens`).
#[must_use]
pub fn estimate_request_input_tokens(options: &GenerateOptions) -> u64 {
    let mut tokens = 0u64;
    if let Some(system) = options.system.as_deref()
        && !system.is_empty()
    {
        tokens = tokens.saturating_add(ceil_div_4(utf16_len(system)).saturating_add(ROLE_OVERHEAD));
    }
    for message in &options.messages {
        let priced = match message {
            RequestMessage::Durable(fr_wire::message::Message::Known(known)) => {
                if known.role_name() == "system" {
                    estimate_system_message(known.content())
                } else {
                    estimate_content(known.content()).saturating_add(ROLE_OVERHEAD)
                }
            }
            RequestMessage::Durable(fr_wire::message::Message::Other(raw)) => {
                let content = content_of_raw(raw);
                let system = raw.get("role").and_then(serde_json::Value::as_str) == Some("system");
                if system {
                    estimate_system_message(&content)
                } else {
                    estimate_content(&content).saturating_add(ROLE_OVERHEAD)
                }
            }
            RequestMessage::UserInput { content } => {
                estimate_content(content).saturating_add(ROLE_OVERHEAD)
            }
        };
        tokens = tokens.saturating_add(priced);
    }
    if let Some(tools) = options.tools.as_deref()
        && !tools.is_empty()
    {
        tokens =
            tokens.saturating_add(ceil_div_4(json_utf16_len(tools)).saturating_add(BLOCK_OVERHEAD));
    }
    tokens
}

/// Output cap for one request (dsh `fittedRequestCap`): the configured cap,
/// or the room minus its margin when that is smaller; never below 1,024
/// tokens unless the configured cap is.
#[must_use]
pub fn fitted_request_cap(max_tokens: u64, context_window: u64, input_tokens: u64) -> u64 {
    let room = context_window.saturating_sub(input_tokens);
    let margin = MARGIN_TOKENS.min(room / MARGIN_ROOM_SHARE);
    let fitted = max_tokens.min(room.saturating_sub(margin));
    MIN_REQUEST_TOKENS.min(max_tokens).max(fitted)
}

/// Output cap for one summary request inside the summary model's context
/// window (dsh compaction-basic `fittedOutputCap`).
///
/// The configured cap, or the room minus its margin when that is smaller.
/// Unlike [`fitted_request_cap`], the result is not clamped to a positive
/// floor: an input that fills the window leaves a non-positive cap.
#[must_use]
#[expect(
    clippy::cast_precision_loss,
    clippy::cast_possible_truncation,
    reason = "dsh computes this in JS Numbers (f64) and floors it; the budgets stay far below 2^53 and the floor is the specified truncation"
)]
pub fn fitted_output_cap(max_tokens: i64, context_window: i64, input_tokens: i64) -> i64 {
    let room = (context_window - input_tokens) as f64;
    let margin = (MARGIN_TOKENS as f64).min(room / MARGIN_ROOM_SHARE as f64);
    (max_tokens as f64).min((room - margin).floor()) as i64
}

/// Largest input whose [`fitted_output_cap`] still reaches a minimum output
/// (dsh compaction-basic `inputBudget`).
#[must_use]
pub fn input_budget(min_summary_tokens: i64, context_window: i64) -> i64 {
    let margin_tokens = i64::try_from(MARGIN_TOKENS).unwrap_or(i64::MAX);
    let share = i64::try_from(MARGIN_ROOM_SHARE).unwrap_or(1);
    let room = if min_summary_tokens <= margin_tokens.saturating_mul(share - 1) {
        min_summary_tokens
            .saturating_mul(share)
            .saturating_add(share - 2)
            / (share - 1)
    } else {
        min_summary_tokens.saturating_add(margin_tokens)
    };
    context_window.saturating_sub(room)
}

/// Compute the output cap for one request inside its model's context window
/// (dsh `fitOutputCap`): the fitted cap, or `None` when `maxTokens` or the
/// context window is absent.
#[must_use]
pub fn fit_output_cap(options: &GenerateOptions, context_window: Option<u64>) -> Option<u64> {
    let configured = options.max_tokens?;
    let window = context_window?;
    Some(fitted_request_cap(
        configured,
        window,
        estimate_request_input_tokens(options),
    ))
}

/// The cap to send the adapter in place of the request's own `maxTokens`:
/// `Some(lowered)` only when the fit lowered it below the configured cap.
#[must_use]
pub fn lowered_output_cap(options: &GenerateOptions, context_window: Option<u64>) -> Option<u64> {
    let configured = options.max_tokens?;
    let fitted = fit_output_cap(options, context_window)?;
    (fitted < configured).then_some(fitted)
}

/// The runtime's dispatch step (dsh `LlmRuntime.generate`): rewrite the
/// request's `maxTokens` to the fitted cap when it was lowered, and return
/// that lowered cap for the finish-chunk stamp.
pub(crate) fn apply_output_cap(
    request: &mut GenerateOptions,
    context_window: Option<u64>,
) -> Option<u64> {
    let lowered = lowered_output_cap(request, context_window);
    if let Some(cap) = lowered {
        request.max_tokens = Some(cap);
    }
    lowered
}

/// Stamp the lowered cap on a `max-tokens` finish chunk (dsh
/// `2026-12-23-max-tokens-lowered-cap`: the finish reason carries the cap
/// the adapter received); every other chunk passes through unchanged.
#[must_use]
pub fn tag_lowered_cap(chunk: StreamChunk, lowered: Option<u64>) -> StreamChunk {
    let Some(lowered) = lowered else {
        return chunk;
    };
    match chunk {
        StreamChunk::Known(KnownStreamChunk::Finish {
            reason: FinishReason::Known(FinishReasonKind::MaxTokens { .. }),
            replay_state,
            request_id,
            trace_id,
        }) => StreamChunk::Known(KnownStreamChunk::Finish {
            reason: FinishReason::Known(FinishReasonKind::MaxTokens {
                max_tokens: Some(lowered),
            }),
            replay_state,
            request_id,
            trace_id,
        }),
        other => other,
    }
}

#[cfg(test)]
mod tests;
