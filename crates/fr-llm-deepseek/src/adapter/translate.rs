use super::{READ_WINDOW_BYTES, caller_aborted, sse_failure, static_error};
use crate::request_extensions::ExtensionRequest;
use crate::request_extensions::ExtensionsOutcome;
use crate::request_extensions::OmittedReporter;
use crate::request_extensions::PreparedExtensionSeam;
use crate::request_extensions::UnacceptedReporter;
use crate::request_extensions::prepare_request_extensions;
use crate::sse::SseFrame;
use crate::sse::SseOutput;
use crate::sse::SseParser;
use crate::translate::Translator;
use crate::transport::provider_error;
use crate::types::Dependencies;
use crate::types::RequestErrorFacts;
use fr_llm::adapter::GenerateOptions;
use fr_llm::chunk_channel::ChunkSender;
use fr_llm::error::EMPTY_RESPONSE_CODE;
use fr_llm::error::LlmError;
use fr_timeout::IdleWatchdog;
use std::io::Read;
use std::sync::Arc;

/// Why one request attempt failed (dsh's thrown-error domain inside the
/// request generator: `LlmError` values pass the generate-level mapping
/// untouched, anything else wraps as `TRANSPORT`).
pub(super) enum RequestFailure {
    /// A provider-neutral failure.
    Llm(LlmError),
    /// A failure outside the LLM taxonomy (attachment pipeline, local
    /// index, transport seam); carries its detail for the credential
    /// classifier and the transport wrap.
    Other(String),
}

impl RequestFailure {
    /// The message/code view the credential classifier maps (dsh hands
    /// the raw error).
    pub(super) fn facts(&self) -> RequestErrorFacts {
        match self {
            Self::Llm(error) => RequestErrorFacts {
                message: error.message().to_owned(),
                code: error.code().to_owned(),
            },
            Self::Other(detail) => RequestErrorFacts {
                message: detail.clone(),
                code: String::new(),
            },
        }
    }
}

/// Build one attempt's request extensions: the two dsh reporter closures,
/// the extension request view, and the contributed preparation seam.
pub(super) fn prepare_extensions(
    dependencies: &Dependencies,
    options: &GenerateOptions,
    body: &serde_json::Value,
) -> Result<ExtensionsOutcome, RequestFailure> {
    let on_omitted: OmittedReporter = {
        let dependencies = dependencies.clone();
        let provider = options.provider.clone();
        let model = options.model.clone();
        Arc::new(move |fields: &[String], error: &str| {
            if let Some(report) = &dependencies.on_extensions_omitted {
                report(&provider, &model, fields, error);
            }
        })
    };
    let on_unaccepted: UnacceptedReporter = {
        let dependencies = dependencies.clone();
        let provider = options.provider.clone();
        let model = options.model.clone();
        Arc::new(move |error: &str| {
            if let Some(report) = &dependencies.on_extensions_unaccepted {
                report(&provider, &model, error);
            }
        })
    };
    let request = ExtensionRequest {
        body,
        session_id: options.session_id.as_ref().map(fr_wire::SessionId::as_str),
        purpose: options.purpose.as_deref(),
        signal: options.signal.as_ref(),
    };
    let prepare: Option<&PreparedExtensionSeam<'_>> =
        dependencies.prepare_extensions.as_ref().map(|callback| {
            let seam: &PreparedExtensionSeam<'_> = callback.as_ref();
            seam
        });
    prepare_request_extensions(body, &request, prepare, &on_omitted, on_unaccepted)
        .map_err(RequestFailure::Llm)
}

/// Consume one streamed response body (dsh `yield* translate(parseSse(
/// response.body, activity))`): incremental UTF-8 decoding at chunk
/// boundaries, SSE framing with per-output activity pulses, per-frame
/// validation identical to [`crate::sse::parse_sse`], and the
/// `message_stop` settlement check at end of body.
pub(super) fn consume_response(
    dependencies: &Dependencies,
    body: Box<dyn Read + Send>,
    options: &GenerateOptions,
    watchdog: &IdleWatchdog,
    sender: &ChunkSender,
    headers: &[(String, String)],
) -> Result<(), RequestFailure> {
    let mut reader = body;
    // The response's request/trace identifiers ride the terminal finish
    // (dsh `responseIdentity` read before the stream is consumed).
    let lookup = |name: &str| {
        headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
    };
    let (request_id, trace_id) = crate::transport::response_identity(&lookup);
    let mut translator = Translator::new(options.model.clone()).with_identity(request_id, trace_id);
    let mut parser = SseParser::default();
    // A UTF-8 code point may straddle read windows; the decoder holds the
    // trailing partial bytes until the point completes (dsh's
    // `TextDecoderStream`).
    let mut pending: Vec<u8> = Vec::new();
    let mut window = [0_u8; READ_WINDOW_BYTES];
    let mut received = false;
    loop {
        if watchdog.check() {
            return Err(RequestFailure::Other("idle deadline elapsed".to_owned()));
        }
        if caller_aborted(options) {
            return Err(RequestFailure::Other("request aborted".to_owned()));
        }
        let read = reader
            .read(&mut window)
            .map_err(|error| RequestFailure::Other(error.to_string()))?;
        if read == 0 {
            if !pending.is_empty() {
                // A truncated trailing code point flushes as replacement
                // text (TextDecoderStream semantics) and carries no frame.
                pending.clear();
                feed_text(
                    "\u{FFFD}",
                    &mut parser,
                    &mut translator,
                    watchdog,
                    sender,
                    dependencies,
                )?;
            }
            if !received {
                return Err(RequestFailure::Llm(static_error(
                    "DeepSeek Messages returned no response body",
                    EMPTY_RESPONSE_CODE,
                )));
            }
            translator.end_of_stream().map_err(RequestFailure::Llm)?;
            return Ok(());
        }
        received = true;
        watchdog.pulse();
        pending.extend_from_slice(&window[..read]);
        while let Err(error) = std::str::from_utf8(&pending) {
            let valid = error.valid_up_to();
            if valid > 0 {
                let text = std::str::from_utf8(&pending[..valid])
                    .expect("valid_up_to bounds a valid UTF-8 prefix");
                feed_text(
                    text,
                    &mut parser,
                    &mut translator,
                    watchdog,
                    sender,
                    dependencies,
                )?;
            }
            if let Some(bad) = error.error_len() {
                // A malformed sequence decodes as one replacement character.
                feed_text(
                    "\u{FFFD}",
                    &mut parser,
                    &mut translator,
                    watchdog,
                    sender,
                    dependencies,
                )?;
                pending.drain(..valid + bad);
            } else {
                pending.drain(..valid);
                break;
            }
        }
        if let Ok(text) = std::str::from_utf8(&pending) {
            feed_text(
                text,
                &mut parser,
                &mut translator,
                watchdog,
                sender,
                dependencies,
            )?;
            pending.clear();
        }
    }
}

/// Feed one decoded text piece through the parser, pulsing on every
/// output: heartbeat comments and dispatched frames are both transport
/// activity for the idle watchdog.
pub(super) fn feed_text(
    text: &str,
    parser: &mut SseParser,
    translator: &mut Translator,
    watchdog: &IdleWatchdog,
    sender: &ChunkSender,
    dependencies: &Dependencies,
) -> Result<(), RequestFailure> {
    for output in parser.feed(text) {
        watchdog.pulse();
        match output {
            SseOutput::Comment => {}
            SseOutput::Frame(frame) => {
                dispatch_frame(&frame, translator, sender, dependencies)?;
            }
        }
    }
    Ok(())
}

/// Validate and translate one dispatched frame with the checks of
/// [`crate::sse::parse_sse`] (JSON shape, object shape, event-type
/// cross-check, in-band error classification).
pub(super) fn dispatch_frame(
    frame: &SseFrame,
    translator: &mut Translator,
    sender: &ChunkSender,
    dependencies: &Dependencies,
) -> Result<(), RequestFailure> {
    let raw: serde_json::Value = serde_json::from_str(&frame.data).map_err(|_invalid_json| {
        RequestFailure::Llm(sse_failure("DeepSeek Messages SSE contains invalid JSON"))
    })?;
    let Some(object) = raw.as_object() else {
        return Err(RequestFailure::Llm(sse_failure(
            "DeepSeek Messages expected a JSON object",
        )));
    };
    let Some(kind) = object.get("type").and_then(serde_json::Value::as_str) else {
        return Err(RequestFailure::Llm(sse_failure(
            "DeepSeek Messages SSE event type mismatch",
        )));
    };
    if frame.event.as_deref().is_some_and(|name| name != kind) {
        return Err(RequestFailure::Llm(sse_failure(
            "DeepSeek Messages SSE event type mismatch",
        )));
    }
    if kind == "error" {
        return Err(RequestFailure::Llm(provider_error(
            &raw,
            None,
            None,
            (dependencies.now_ms)(),
        )));
    }
    for chunk in translator
        .translate_event(object)
        .map_err(RequestFailure::Llm)?
    {
        sender.send(chunk).map_err(|_consumer_gone| {
            RequestFailure::Other("stream consumer dropped".to_owned())
        })?;
    }
    Ok(())
}
