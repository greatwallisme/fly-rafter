use super::{OpenAiAdapterOptions, RequestFailure, resolve_versions, static_error};
use crate::codes::UNSUPPORTED_CONTENT_CODE;
use crate::config::ResolvedRouteProfile;
use crate::convert::ConvertContext;
use crate::convert::convert_messages;
use crate::history_transform::IdNormalization;
use crate::history_transform::RouteIdentity;
use crate::history_transform::Turn;
use crate::history_transform::transform_history;
use crate::models::Modality;
use crate::models::ModelDescriptor;
use crate::models::ThinkingLevel;
use crate::responses_stream::ResponsesTranslator;
use crate::transcript::fold_transcript;
use crate::translate::Translator;
use fr_attachment::AttachmentRead;
use fr_llm::adapter::GenerateOptions;
use fr_llm::adapter::RequestMessage;
use fr_llm::error::IMAGE_OFFLOAD_REQUIRED_CODE;
use fr_llm::error::LlmError;
use fr_llm::projection::ImageRepresentation;
use fr_llm::projection::ImageRequestBudget;
use fr_llm::projection::content_has_image;
use fr_llm::projection::offloaded_image_text;
use fr_llm::projection::project_offloaded_images;
use fr_llm::projection::required_image_offload;
use fr_wire::AttachmentId;
use fr_wire::ContentBlock;
use fr_wire::ImageAttachmentRef;
use fr_wire::KnownContentBlock;
use fr_wire::StreamChunk;
use fr_wire::call_config::TokenUsage;
use std::collections::HashMap;

/// The per-operation frozen plan: one profile, its exact model, the
/// validated reasoning effort, and the resolved credential (dsh captures
/// the same facts from one immutable snapshot before its first await).
pub(super) struct RequestPlan {
    pub(super) profile: ResolvedRouteProfile,
    pub(super) model: ModelDescriptor,
    /// `None` is `off` (dsh `profileOptions` maps `off` to `undefined`).
    pub(super) effort: Option<ThinkingLevel>,
    pub(super) api_key: Option<String>,
}

/// The dimensions and byte target one route applies to every request
/// image (dsh `requestImageTarget` over the route budgets).
pub(super) fn route_image_target(
    image: &ImageAttachmentRef,
    profile: &ResolvedRouteProfile,
) -> fr_llm::adapter::ImageRequestTarget {
    let max_image_bytes = {
        let allocated =
            (profile.max_request_image_bytes / profile.request_image_budget_count / 4) * 3;
        allocated.min(profile.request_image_max_bytes)
    };
    let dimension = |value: u64| u32::try_from(value).unwrap_or(u32::MAX);
    let max_width = dimension(
        profile
            .request_image_max_dimension
            .unwrap_or(crate::config::DEFAULT_REQUEST_IMAGE_MAX_WIDTH),
    );
    let max_height = dimension(
        profile
            .request_image_max_dimension
            .unwrap_or(crate::config::DEFAULT_REQUEST_IMAGE_MAX_HEIGHT),
    );
    let dimensions = fr_llm::projection::request_image_dimensions_with_caps(
        image.width,
        image.height,
        profile.request_image_pixel_budget,
        max_width,
        max_height,
    );
    fr_llm::adapter::ImageRequestTarget {
        width: dimensions.width,
        height: dimensions.height,
        max_image_bytes,
        image_target_bytes: max_image_bytes,
    }
}

/// The overflow comparison value: uncached input plus cache-read (dsh
/// `input + cacheRead`).
pub(super) fn usage_input_with_cache_read(usage: &TokenUsage) -> u64 {
    usage
        .cache_read_tokens
        .unwrap_or_default()
        .saturating_add(usage.input_tokens)
}

/// The history-preparation face (dsh `streamWithSnapshot`'s image gates
/// over `toPiContext`): the two model/service gates, the three
/// history-shape refusals, the deterministic request-image versions, the
/// base64 offload bound, and the offloaded-occurrence projection. The
/// returned request carries the projected messages for the transcript
/// fold; the versions feed the conversion seam.
pub(super) fn prepare_history(
    options: &OpenAiAdapterOptions,
    request: &GenerateOptions,
    plan: &RequestPlan,
) -> Result<
    (
        GenerateOptions,
        HashMap<AttachmentId, fr_attachment::request_image::RequestImageAttachment>,
    ),
    RequestFailure,
> {
    // Files are never dispatched natively: every route receives handle
    // text (dsh adapterStream, llm/src/index.ts:1096-1100). The resolver
    // answers None on any face failure, so the projection degrades that
    // occurrence to the no-path arm instead of failing the request.
    let resolve_file_path = |reference: &fr_wire::FileAttachmentRef| {
        options
            .file_read_path
            .as_ref()
            .and_then(|resolve| resolve(reference))
    };
    let request = GenerateOptions {
        messages: fr_llm::projection::project_files_to_text(&request.messages, &resolve_file_path),
        ..request.clone()
    };
    let contains_image = request
        .messages
        .iter()
        .any(|message| content_has_image(&message.content_blocks()));
    if contains_image && !plan.model.input.contains(&Modality::Image) {
        return Err(RequestFailure::Direct(static_error(
            &format!(
                "fr-llm-openai model \"{}\" does not support image input",
                plan.model.id
            ),
            UNSUPPORTED_CONTENT_CODE,
        )));
    }
    let attachments: Option<&dyn AttachmentRead> = if contains_image {
        let Some(store) = options.attachments.as_deref() else {
            return Err(RequestFailure::Direct(static_error(
                "fr-llm-openai image input requires the durable attachment service",
                UNSUPPORTED_CONTENT_CODE,
            )));
        };
        Some(store)
    } else {
        None
    };
    assert_supported_history(&request.messages)?;
    let versions = match attachments {
        Some(store) => resolve_versions(
            store,
            &request.messages,
            &plan.profile,
            request.signal.as_ref(),
        )?,
        None => HashMap::new(),
    };
    // The base64 bound: only `max-bytes` carries (dsh
    // `requiredImageOffload` with no count limit or quanta).
    let budget = ImageRequestBudget {
        representation: ImageRepresentation::Base64,
        max_bytes: Some(plan.profile.max_request_image_bytes),
        max_images: None,
        byte_quantum: None,
        count_quantum: None,
    };
    let offload = required_image_offload(&request.messages, &budget, |reference| {
        versions
            .get(&reference.attachment_id)
            .map_or(reference.bytes, |version| version.bytes)
    });
    if offload > 0 {
        return Err(RequestFailure::Direct(
            LlmError::try_new(
                &format!(
                    "fr-llm-openai request images exceed the {}-byte base64 bound; {offload} \
                     more oldest occurrence(s) must be offloaded.",
                    plan.profile.max_request_image_bytes
                ),
                IMAGE_OFFLOAD_REQUIRED_CODE,
                None,
                None,
                None,
                Some(offload),
            )
            .expect("offload fields satisfy the LlmError invariants"),
        ));
    }
    let access = options.image_access.clone();
    let substitute = |reference: &ImageAttachmentRef| {
        offloaded_image_text(
            reference,
            access
                .as_ref()
                .and_then(|resolve| resolve(reference))
                .as_ref(),
        )
    };
    let projected_request = GenerateOptions {
        messages: project_offloaded_images(&request.messages, &substitute),
        ..request.clone()
    };
    Ok((projected_request, versions))
}

/// The history-shape admission of the image-capable context face (dsh
/// `assertSupportedHistory`, three refusals). Unknown-role messages
/// project no blocks, so no check can fire on them.
///
/// # Errors
/// [`UNSUPPORTED_CONTENT_CODE`] for tool-change blocks outside a
/// developer message, an image in any other in-history role, or a
/// non-text system message.
pub(super) fn assert_supported_history(messages: &[RequestMessage]) -> Result<(), RequestFailure> {
    for message in messages {
        let Some(role) = message.role_name() else {
            continue;
        };
        let blocks = message.content_blocks();
        let shape_rejection = |detail: String| {
            RequestFailure::Direct(static_error(&detail, UNSUPPORTED_CONTENT_CODE))
        };
        if role != "developer"
            && blocks.iter().any(|block| {
                matches!(
                    block,
                    ContentBlock::Known(
                        KnownContentBlock::ToolAddition { .. }
                            | KnownContentBlock::ToolRemoval { .. }
                    )
                )
            })
        {
            return Err(shape_rejection(
                "Tool-change blocks require developer role".to_owned(),
            ));
        }
        if role != "user" && role != "tool" && content_has_image(&blocks) {
            return Err(shape_rejection(format!(
                "fr-llm-openai cannot represent an image in an in-history {role} message"
            )));
        }
        if role == "system"
            && blocks
                .iter()
                .any(|block| !matches!(block, ContentBlock::Known(KnownContentBlock::Text { .. })))
        {
            return Err(shape_rejection(
                "fr-llm-openai cannot represent non-text system messages".to_owned(),
            ));
        }
    }
    Ok(())
}

/// The completions wire messages: the folded transcript through the
/// history transform and conversion, with the folded system prompt
/// prepended as the instruction-role message (the pure layers carry only
/// the conversation turns).
pub(super) fn completions_wire_messages(
    plan: &RequestPlan,
    projected: &GenerateOptions,
    versions: &HashMap<AttachmentId, fr_attachment::request_image::RequestImageAttachment>,
    compat: &crate::compat::ResolvedCompletionsCompat,
) -> (Vec<serde_json::Value>, Vec<Turn>) {
    let folded = fold_transcript(projected);
    let route = RouteIdentity {
        provider: plan.model.provider.as_str(),
        model: plan.model.id.as_str(),
    };
    let supports_images = plan.model.input.contains(&Modality::Image);
    let turns = transform_history(
        &folded.messages,
        &route,
        supports_images,
        IdNormalization::Completions,
    );
    let images = image_resolver(versions);
    let convert_ctx = ConvertContext {
        route,
        compat,
        reasoning: plan.model.reasoning,
        images: &images,
    };
    let mut messages = convert_messages(&turns, &convert_ctx);
    if !folded.system.is_empty() {
        let role = if plan.model.reasoning && compat.supports_developer_role {
            "developer"
        } else {
            "system"
        };
        messages.insert(
            0,
            serde_json::json!({ "role": role, "content": folded.system }),
        );
    }
    (messages, turns)
}

/// The wire-carrying value of one media type (the serde rename face).
pub(super) fn media_type_str(media_type: fr_wire::content::ImageMediaType) -> String {
    serde_json::to_value(media_type)
        .ok()
        .and_then(|value| value.as_str().map(str::to_owned))
        .unwrap_or_default()
}

/// The adapter-side image bytes resolution: the pre-resolved version of
/// one reference (a miss drops the part — the degenerate
/// attachment-service face the conversion layer documents).
pub(super) fn image_resolver(
    versions: &HashMap<AttachmentId, fr_attachment::request_image::RequestImageAttachment>,
) -> impl Fn(&ImageAttachmentRef) -> Option<(String, Vec<u8>)> + '_ {
    move |reference: &ImageAttachmentRef| {
        versions
            .get(&reference.attachment_id)
            .map(|version| (media_type_str(version.media_type), version.data.clone()))
    }
}

/// Whether the converted history carries tool turns (dsh `hasToolHistory`
/// over the pi-ai messages: a tool result, or an assistant tool call).
pub(super) fn has_tool_history(turns: &[Turn]) -> bool {
    turns.iter().any(|turn| match turn {
        Turn::Tool { .. } => true,
        Turn::Assistant { content, .. } => content.iter().any(|block| {
            matches!(
                block,
                ContentBlock::Known(KnownContentBlock::ToolCall { .. })
            )
        }),
        Turn::User { .. } => false,
    })
}

/// The one-protocol translator face the body loop drives.
pub(super) enum ProtocolTranslator {
    /// The Chat Completions chunk state machine.
    Completions(Translator),
    /// The Responses event state machine.
    Responses(ResponsesTranslator),
}

impl ProtocolTranslator {
    /// Translate one decoded SSE frame's data object.
    pub(super) fn translate_frame(
        &mut self,
        frame: &serde_json::Map<String, serde_json::Value>,
    ) -> Result<Vec<StreamChunk>, LlmError> {
        match self {
            Self::Completions(translator) => translator.translate_chunk(frame),
            Self::Responses(translator) => translator.translate_event(frame),
        }
    }

    /// Close the stream and produce the terminal chunks.
    pub(super) fn end_of_stream(&mut self) -> Result<Vec<StreamChunk>, LlmError> {
        match self {
            Self::Completions(translator) => translator.end_of_stream(),
            Self::Responses(translator) => translator.end_of_stream(),
        }
    }

    /// The accumulated usage (the error-event settlement face).
    pub(super) const fn usage(&self) -> TokenUsage {
        match self {
            Self::Completions(translator) => translator.usage(),
            Self::Responses(translator) => translator.usage(),
        }
    }

    /// The content blocks produced so far.
    pub(super) const fn blocks_len(&self) -> usize {
        match self {
            Self::Completions(translator) => translator.blocks_len(),
            Self::Responses(translator) => translator.blocks_len(),
        }
    }
}
