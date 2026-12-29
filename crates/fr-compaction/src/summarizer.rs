//! Default one-shot summarization vocabulary and durable checkpoint framing
//! (dsh compaction-basic/src/summarizer.ts 1:1).
//!
//! The framing constants are script-extracted
//! (`scripts/source/sync-from-dsh.py compaction-prompts`). The `summarizeWithLlm` body — the
//! LLM-seam consumer — assembles with the engine shell at 17f; the pure face
//! (types, framing, finish mapping, and the text-only projection) is
//! complete here.

use fr_wire::call_config::FinishReason;
use fr_wire::content::KnownContentBlock;
use fr_wire::{ContentBlock, Message, ToolSchema};

use crate::prompts_v4::{
    CHECKPOINT_PREAMBLE, RECENT_CLOSE_TAG, RECENT_MESSAGES_NOTE_INCLUDED,
    RECENT_MESSAGES_NOTE_OMITTED, RECENT_OPEN_TAG, SUMMARY_CLOSE_TAG, SUMMARY_OPEN_TAG,
};

/// The replayed conversation surface the summarizer condenses (dsh
/// `SummarizationInput`).
///
/// Reproducing the last routed request's system prompt, tools, and leading
/// messages verbatim lets the auxiliary call reuse the provider's warm
/// prefix cache; the trailing compaction instruction is then the only novel
/// input.
#[derive(Debug, Clone, PartialEq)]
pub struct SummarizationInput {
    /// The conversation's tool schemas, reused for prefix-cache alignment;
    /// absent when the request carried none.
    pub tools: Option<Vec<ToolSchema>>,
    /// The derived system head, when present, followed by the shadowed
    /// region in surface order.
    pub messages: Vec<Message>,
    /// Estimated tokens of `tools` and `messages` in one request.
    pub input_tokens: i64,
}

/// Safe summary content plus the exact auxiliary call envelope recorded
/// with it (dsh `SummaryResult`).
///
/// The dsh discriminated union collapses to the optional pair — the wire
/// faces are identical up to the optional key.
#[derive(Debug, Clone, PartialEq)]
pub struct SummaryResult {
    /// Safe text-only model output.
    pub summary: Vec<ContentBlock>,
    /// Complete provider output before the text-only summary projection.
    pub raw_output: Option<Vec<ContentBlock>>,
    /// Marks the result the product of exactly one call through this
    /// context's LLM seam; absent for an unmarked template, remote, or other
    /// summarizer.
    pub llm_stream_call: bool,
    /// The provider route that wrote the summary.
    pub provider: String,
    /// The model that wrote the summary.
    pub model: String,
    /// The generation cap the summarize call sent, when one applied.
    pub max_tokens: Option<u64>,
    /// Provider-reported usage for the summarization request, when emitted.
    pub usage: Option<fr_wire::call_config::TokenUsage>,
}

/// The quote placement and failed-call policy of one checkpoint frame (dsh
/// `frameSummary`'s `quote` argument).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct QuoteOptions {
    /// Place the quoted dialogue before the summary instead of after it.
    pub quote_before_summary: bool,
    /// Whether the quoted dialogue includes tool calls whose result is an
    /// error.
    pub include_failed_tool_calls: bool,
}

/// Wrap raw summary blocks in the durable checkpoint framing (dsh
/// `frameSummary`), with the recorded recent messages after the summary (or
/// before it when `quote.quote_before_summary`).
#[must_use]
pub fn frame_summary(
    summary: &[ContentBlock],
    recent_messages: Option<&str>,
    quote: QuoteOptions,
) -> Vec<ContentBlock> {
    let mut head = CHECKPOINT_PREAMBLE.to_owned();
    let mut tail = SUMMARY_CLOSE_TAG.to_owned();
    if let Some(recent) = recent_messages {
        let recent_block = format!("\n\n{RECENT_OPEN_TAG}\n{recent}\n{RECENT_CLOSE_TAG}");
        let note = if quote.include_failed_tool_calls {
            RECENT_MESSAGES_NOTE_INCLUDED
        } else {
            RECENT_MESSAGES_NOTE_OMITTED
        };
        head = format!("{CHECKPOINT_PREAMBLE} {note}");
        if quote.quote_before_summary {
            head.push_str(&recent_block);
        } else {
            tail.push_str(&recent_block);
        }
    }
    let mut framed = Vec::with_capacity(summary.len() + 2);
    framed.push(text_block(&format!("{head}\n\n{SUMMARY_OPEN_TAG}")));
    framed.extend(summary.iter().cloned());
    framed.push(text_block(&tail));
    framed
}

/// Map a terminal summarization finish to its fail-closed error (dsh
/// `finishError`).
///
/// `error` and `aborted` finishes carry the failure facts verbatim;
/// `max-tokens` maps to the fixed truncated-checkpoint diagnostic with the
/// `MAX_TOKENS` code; every other finish succeeded.
#[must_use]
pub fn finish_error(finish: &FinishReason) -> Option<CompactionFailure> {
    match finish {
        FinishReason::Known(fr_wire::call_config::FinishReasonKind::MaxTokens { .. }) => {
            Some(CompactionFailure::Llm {
                message: "summarization truncated at the token cap (incomplete checkpoint)"
                    .to_owned(),
                code: Some("MAX_TOKENS".to_owned()),
                failure: None,
            })
        }
        FinishReason::Known(
            fr_wire::call_config::FinishReasonKind::Aborted { failure }
            | fr_wire::call_config::FinishReasonKind::Error { failure },
        ) => Some(CompactionFailure::Llm {
            message: failure.message.clone(),
            code: Some(failure.code.clone()),
            failure: Some(Box::new(failure.clone())),
        }),
        _ => None,
    }
}

/// Reject visual output and keep only text before synthesizing a user
/// message (dsh `summaryText`).
///
/// # Errors
///
/// Returns the `UNSUPPORTED_CONTENT` failure when any block is an image.
pub fn summary_text(blocks: &[ContentBlock]) -> Result<Vec<ContentBlock>, CompactionFailure> {
    if blocks
        .iter()
        .any(|block| matches!(block, ContentBlock::Known(KnownContentBlock::Image { .. })))
    {
        return Err(CompactionFailure::Llm {
            message: "compaction summary cannot contain image output".to_owned(),
            code: Some("UNSUPPORTED_CONTENT".to_owned()),
            failure: None,
        });
    }
    Ok(blocks
        .iter()
        .filter(|block| matches!(block, ContentBlock::Known(KnownContentBlock::Text { .. })))
        .cloned()
        .collect())
}

fn text_block(text: &str) -> ContentBlock {
    ContentBlock::Known(KnownContentBlock::Text {
        text: text.to_owned(),
    })
}

/// One opaque failure flowing through a compaction transaction (dsh passes
/// the thrown value through; fr classifies it so the recovery arm and the
/// manual classifier can match on it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompactionFailure {
    /// The selected span or whole surface changed under the transaction
    /// (dsh `SurfaceChangedError`); the message is the verbatim diagnostic.
    SurfaceChanged(String),
    /// The summary request was not sent: its input leaves less than
    /// `minSummaryTokens` of output in the summary model's context window
    /// (dsh `SummaryTooLargeError`, code `COMPACTION_SUMMARY_TOO_LARGE`).
    SummaryTooLarge {
        /// The verbatim diagnostic message.
        message: String,
        /// Largest input estimate the same route accepts.
        input_budget_tokens: i64,
    },
    /// An LLM-seam or other coded failure: the message plus the provider
    /// error code when one applies (`MAX_TOKENS`, `UNSUPPORTED_CONTENT`,
    /// `CONTEXT_WINDOW_EXCEEDED`, `IMAGE_OFFLOAD_REQUIRED`, ...). A
    /// provider failure carries the full wire failure facts (the dsh
    /// `LlmError` keeps the failure object; the summary-error recovery
    /// consumer reads `offloadImages` off it).
    Llm {
        /// The verbatim failure message.
        message: String,
        /// The provider error code, when one applies.
        code: Option<String>,
        /// The full provider failure facts, when the failure came from a
        /// provider finish (absent for the synthesized `MAX_TOKENS` and
        /// `UNSUPPORTED_CONTENT` diagnostics, mirroring the dsh arms that
        /// build a bare coded error). Boxed so the enum stays small —
        /// the failure rides hot closures.
        failure: Option<Box<fr_wire::Failure>>,
    },
    /// Any other backend diagnostic, carried verbatim.
    Other(String),
}

impl CompactionFailure {
    /// The verbatim diagnostic message.
    #[must_use]
    pub fn message(&self) -> &str {
        match self {
            Self::SurfaceChanged(message)
            | Self::SummaryTooLarge { message, .. }
            | Self::Llm { message, .. }
            | Self::Other(message) => message,
        }
    }

    /// The provider error code when one applies (the dsh `LlmError.code`).
    #[must_use]
    pub fn code(&self) -> Option<&str> {
        match self {
            Self::SummaryTooLarge { .. } => Some("COMPACTION_SUMMARY_TOO_LARGE"),
            Self::Llm { code, .. } => code.as_deref(),
            Self::SurfaceChanged(_) | Self::Other(_) => None,
        }
    }
}

/// Whether a summary failed for lack of space in the context window (dsh
/// `isSummarySizeFailure`): the request was not sent for that reason, or the
/// provider rejected its size.
#[must_use]
pub fn is_summary_size_failure(error: &CompactionFailure) -> bool {
    matches!(error, CompactionFailure::SummaryTooLarge { .. })
        || matches!(
            error,
            CompactionFailure::Llm { code: Some(code), .. }
                if code == fr_llm::error::CONTEXT_WINDOW_EXCEEDED_CODE
        )
}

/// Whether a summary failed because of the request's input (dsh
/// `isSummaryInputFailure`): no other model is tried for it.
#[must_use]
pub fn is_summary_input_failure(error: &CompactionFailure) -> bool {
    is_summary_size_failure(error)
        || matches!(
            error,
            CompactionFailure::Llm { code: Some(code), .. }
                if code == fr_llm::error::IMAGE_OFFLOAD_REQUIRED_CODE
        )
}

impl std::fmt::Display for CompactionFailure {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.message())
    }
}

impl std::error::Error for CompactionFailure {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::prompts_v4::COMPACTION_INSTRUCTION;
    use fr_wire::call_config::FinishReasonKind;

    fn text(value: &str) -> ContentBlock {
        ContentBlock::Known(KnownContentBlock::Text {
            text: value.to_owned(),
        })
    }

    #[test]
    fn frames_the_checkpoint_with_the_extracted_brackets() {
        let framed = frame_summary(&[text("body")], None, QuoteOptions::default());
        assert_eq!(framed.len(), 3);
        assert_eq!(
            framed[0],
            text(&format!("{CHECKPOINT_PREAMBLE}\n\n{SUMMARY_OPEN_TAG}"))
        );
        assert_eq!(framed[1], text("body"));
        assert_eq!(framed[2], text(SUMMARY_CLOSE_TAG));
        assert_eq!(SUMMARY_OPEN_TAG, "<compacted-summary>");
        assert_eq!(SUMMARY_CLOSE_TAG, "</compacted-summary>");
        assert!(
            CHECKPOINT_PREAMBLE
                .starts_with("This is an automatically generated checkpoint condensing")
        );
        assert!(COMPACTION_INSTRUCTION.contains("CONTEXT CHECKPOINT COMPACTION"));
        assert!(COMPACTION_INSTRUCTION.contains("contains an earlier <compacted-summary> block"));
    }

    #[test]
    fn frames_recent_messages_after_or_before_the_summary() {
        let after = frame_summary(&[text("body")], Some("[User] hi"), QuoteOptions::default());
        assert_eq!(
            after[0],
            text(&format!(
                "{CHECKPOINT_PREAMBLE} {RECENT_MESSAGES_NOTE_OMITTED}\n\n{SUMMARY_OPEN_TAG}"
            ))
        );
        assert_eq!(
            after[2],
            text(&format!(
                "{SUMMARY_CLOSE_TAG}\n\n{RECENT_OPEN_TAG}\n[User] hi\n{RECENT_CLOSE_TAG}"
            ))
        );
        let before = frame_summary(
            &[text("body")],
            Some("[User] hi"),
            QuoteOptions {
                quote_before_summary: true,
                include_failed_tool_calls: true,
            },
        );
        assert_eq!(
            before[0],
            text(&format!(
                "{CHECKPOINT_PREAMBLE} {RECENT_MESSAGES_NOTE_INCLUDED}\n\n{RECENT_OPEN_TAG}\n[User] hi\n{RECENT_CLOSE_TAG}\n\n{SUMMARY_OPEN_TAG}"
            ))
        );
        assert_eq!(before[2], text(SUMMARY_CLOSE_TAG));
    }

    #[test]
    fn maps_finish_faces_to_fail_closed_errors() {
        let max_tokens = FinishReason::Known(FinishReasonKind::MaxTokens { max_tokens: None });
        assert_eq!(
            finish_error(&max_tokens).expect("max tokens"),
            CompactionFailure::Llm {
                message: "summarization truncated at the token cap (incomplete checkpoint)"
                    .to_owned(),
                code: Some("MAX_TOKENS".to_owned()),
                failure: None,
            }
        );
        let aborted = FinishReason::Known(FinishReasonKind::Aborted {
            failure: fr_wire::call_config::Failure {
                message: "cancelled".to_owned(),
                code: "ABORTED".to_owned(),
                status: None,
                provider_retry_after_ms: None,
                request_id: None,
                offload_images: None,
                trace_id: None,
            },
        });
        assert_eq!(
            finish_error(&aborted).expect("aborted"),
            CompactionFailure::Llm {
                message: "cancelled".to_owned(),
                code: Some("ABORTED".to_owned()),
                failure: Some(Box::new(fr_wire::call_config::Failure {
                    message: "cancelled".to_owned(),
                    code: "ABORTED".to_owned(),
                    status: None,
                    provider_retry_after_ms: None,
                    request_id: None,
                    offload_images: None,
                    trace_id: None,
                })),
            }
        );
        let stop = FinishReason::Known(FinishReasonKind::Stop);
        assert_eq!(finish_error(&stop), None);
    }

    #[test]
    fn classifies_summary_size_and_input_failures() {
        let too_large = CompactionFailure::SummaryTooLarge {
            message: "too large".to_owned(),
            input_budget_tokens: 10,
        };
        assert!(is_summary_size_failure(&too_large));
        assert!(is_summary_input_failure(&too_large));
        assert_eq!(too_large.code(), Some("COMPACTION_SUMMARY_TOO_LARGE"));
        let overflow = CompactionFailure::Llm {
            message: "overflow".to_owned(),
            code: Some(fr_llm::error::CONTEXT_WINDOW_EXCEEDED_CODE.to_owned()),
            failure: None,
        };
        assert!(is_summary_size_failure(&overflow));
        let offload = CompactionFailure::Llm {
            message: "offload".to_owned(),
            code: Some(fr_llm::error::IMAGE_OFFLOAD_REQUIRED_CODE.to_owned()),
            failure: None,
        };
        assert!(!is_summary_size_failure(&offload));
        assert!(is_summary_input_failure(&offload));
        let other = CompactionFailure::Other("other".to_owned());
        assert!(!is_summary_input_failure(&other));
    }

    #[test]
    fn rejects_image_output_and_keeps_only_text() {
        let image = ContentBlock::Known(KnownContentBlock::Image {
            attachment: fr_wire::ImageAttachmentRef {
                attachment_id: fr_wire::AttachmentId::new("a"),
                media_type: fr_wire::ImageMediaType::Png,
                bytes: 3,
                width: 1,
                height: 1,
                name: Some("a.png".to_owned()),
                original_dimensions: None,
            },
            offloaded: None,
        });
        let error = summary_text(&[text("head"), image, text("tail")]).expect_err("image");
        assert_eq!(
            error,
            CompactionFailure::Llm {
                message: "compaction summary cannot contain image output".to_owned(),
                code: Some("UNSUPPORTED_CONTENT".to_owned()),
                failure: None,
            }
        );
        let reasoning = ContentBlock::Known(KnownContentBlock::Reasoning {
            text: "thinking".to_owned(),
        });
        let kept = summary_text(&[text("head"), reasoning, text("tail")]).expect("kept");
        assert_eq!(kept, vec![text("head"), text("tail")]);
    }
}
