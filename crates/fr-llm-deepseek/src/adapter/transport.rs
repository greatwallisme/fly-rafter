use super::{RequestFailure, consume_response, image_access_view, prepare_extensions};
use crate::codes::MALFORMED_RESPONSE_CODE;
use crate::file_store::DeepSeekFileStore;
use crate::file_store::FileConnection;
use crate::file_store::FileStoreError;
use crate::file_store::FileStoreOptions;
use crate::images::PrepareImagesError;
use crate::images::inline_images;
use crate::images::prepare_file_ids;
use crate::images::prepare_images;
use crate::messages_api::ANTHROPIC_VERSION;
use crate::messages_api::messages_api_root;
use crate::messages_api::request_betas;
use crate::request_files::FileResolutionFailure;
use crate::request_files::RequestFiles;
use crate::serialize::serialize;
use crate::transport::provider_error;
use crate::transport::provider_error_detail;
use crate::types::ConnectionOptions;
use crate::types::Dependencies;
use crate::types::RequestAuth;
use fr_llm::adapter::AbortSignal;
use fr_llm::adapter::GenerateOptions;
use fr_llm::attribution::attribution_headers;
use fr_llm::chunk_channel::ChunkSender;
use fr_llm::chunk_channel::chunk_channel;
use fr_llm::error::ABORTED_CODE;
use fr_llm::error::LlmError;
use fr_llm::error::TIMEOUT_CODE;
use fr_llm::error::TRANSPORT_CODE;
use fr_net::http::HttpMethod;
use fr_net::http::HttpRequest;
use fr_net::http::is_refused_redirect;
use fr_timeout::IdleWatchdog;
use fr_timeout::idle_watchdog;
use fr_timeout::timeout_of;
use fr_wire::ImageAttachmentRef;
use fr_wire::StreamChunk;
use futures_core::Stream;
use std::io::Read;
use std::pin::Pin;
use std::sync::Arc;

/// The Messages transport's idle-watchdog code (dsh `'MESSAGES_IDLE'`).
pub(super) const MESSAGES_IDLE: &str = "MESSAGES_IDLE";

/// The terminal error record's type tag (Q73-A; adapter-private value
/// domain of the merge-extensible `StreamChunk::Other` face).
pub(super) const FR_ERROR_TYPE: &str = "fr-error";

/// The protocol family label used when no provider name is set (dsh
/// `'DeepSeek'`).
pub(super) const PROVIDER_FAMILY_NAME: &str = "DeepSeek";

/// The read window of the response body loop: deadline checks and
/// activity pulses happen at most one window apart.
pub(super) const READ_WINDOW_BYTES: usize = 8192;

/// Run one generation's request on a plugin-owned worker thread (Q69-B)
/// and stream its chunks from the shared chunk channel. The worker owns
/// the full `Result` channel of the execution and, on failure, sends the
/// terminal fr-error record before closing the channel (Q73-A). Every
/// chunk and the close wake the consumer
/// ([`chunk_channel`] contract), so reasoning and text stream
/// incrementally instead of batching at settlement.
pub(super) fn spawn_generation(
    dependencies: Dependencies,
    options: GenerateOptions,
    connection: ConnectionOptions,
) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
    let (sender, stream) = chunk_channel();
    let worker_sender = sender.clone();
    let spawned = std::thread::Builder::new()
        .name("fr-llm-deepseek".to_owned())
        .spawn(move || {
            let outcome = run_stream(&dependencies, &options, &connection, &worker_sender);
            if let Err(error) = outcome {
                let _ = worker_sender.send(fr_error_record(&error));
            }
            drop(worker_sender);
        });
    if spawned.is_err() {
        let _ = sender.send(fr_error_record(&transport_wrapped()));
    }
    stream
}

/// A stream that carries one refusal or transport-start failure record.
pub(super) fn terminal_error_stream(
    error: &LlmError,
) -> Pin<Box<dyn Stream<Item = StreamChunk> + Send>> {
    let (sender, stream) = chunk_channel();
    let _ = sender.send(fr_error_record(error));
    drop(sender);
    stream
}

/// The adapter-private terminal error record (Q73-A): the field names are
/// verbatim and the value domain is owned by this adapter.
pub(super) fn fr_error_record(error: &LlmError) -> StreamChunk {
    let mut record = serde_json::Map::new();
    record.insert(
        "type".to_owned(),
        serde_json::Value::String(FR_ERROR_TYPE.to_owned()),
    );
    record.insert(
        "message".to_owned(),
        serde_json::Value::String(error.message().to_owned()),
    );
    record.insert(
        "code".to_owned(),
        serde_json::Value::String(error.code().to_owned()),
    );
    StreamChunk::Other(record)
}

/// The dsh `generate` mapping over the request outcome: a watchdog
/// timeout wins first, then caller cancellation, then LLM passthrough,
/// and anything else becomes the fixed transport failure (adapter.ts
/// :76-80; fr carries no cause chain because `LlmError` has none).
pub(super) fn run_stream(
    dependencies: &Dependencies,
    options: &GenerateOptions,
    connection: &ConnectionOptions,
    sender: &ChunkSender,
) -> Result<(), LlmError> {
    let watchdog = idle_watchdog(None, connection.stream_idle_timeout_ms, MESSAGES_IDLE)
        .map_err(|_rejected| transport_wrapped())?;
    match run_request(dependencies, options, connection, &watchdog, sender) {
        Ok(()) => Ok(()),
        Err(failure) => {
            if timeout_of(watchdog.signal().reason(), Some(MESSAGES_IDLE)).is_some() {
                Err(static_error(
                    "DeepSeek Messages stream idle timeout",
                    TIMEOUT_CODE,
                ))
            } else if caller_aborted(options) {
                Err(static_error(
                    "DeepSeek Messages request aborted",
                    ABORTED_CODE,
                ))
            } else {
                match failure {
                    RequestFailure::Llm(error) => Err(error),
                    RequestFailure::Other(_detail) => Err(transport_wrapped()),
                }
            }
        }
    }
}

/// One model request (dsh `request`): the credential classifier wraps the
/// whole pipeline, and a mapper failure preserves the original error.
pub(super) fn run_request(
    dependencies: &Dependencies,
    options: &GenerateOptions,
    connection: &ConnectionOptions,
    watchdog: &IdleWatchdog,
    sender: &ChunkSender,
) -> Result<(), RequestFailure> {
    if caller_aborted(options) {
        return Err(RequestFailure::Other("request aborted".to_owned()));
    }
    let auth = (dependencies.resolve_auth)(connection).map_err(RequestFailure::Llm)?;
    match request_attempt(dependencies, options, connection, watchdog, &auth, sender) {
        Ok(()) => Ok(()),
        Err(failure) => {
            let Some(map) = &auth.on_request_error else {
                return Err(failure);
            };
            match map(&failure.facts()) {
                Ok(mapped) => Err(RequestFailure::Llm(mapped)),
                Err(_mapper_failed) => Err(failure),
            }
        }
    }
}

/// The request pipeline's retry loop (dsh `request` body): the
/// file-consumption projection, image preparation, at most one inline
/// fallback, at most one stale-file-id retry, then the streaming POST.
pub(super) fn request_attempt(
    dependencies: &Dependencies,
    options: &GenerateOptions,
    connection: &ConnectionOptions,
    watchdog: &IdleWatchdog,
    auth: &RequestAuth,
    sender: &ChunkSender,
) -> Result<(), RequestFailure> {
    // Files are never dispatched natively: every route receives handle
    // text (dsh adapterStream, llm/src/index.ts:1096-1100). The resolver
    // answers None on any face failure, so the projection degrades that
    // occurrence to the no-path arm instead of failing the request.
    let file_read_path = dependencies.file_read_path.clone();
    let resolve_file_path = move |reference: &fr_wire::FileAttachmentRef| {
        file_read_path
            .as_ref()
            .and_then(|resolve| resolve(reference))
    };
    let messages = fr_llm::projection::project_files_to_text(&options.messages, &resolve_file_path);
    let options = GenerateOptions {
        messages,
        ..options.clone()
    };
    let access = image_access_view(dependencies);
    let attachments: Option<&dyn fr_attachment::AttachmentRead> =
        dependencies.attachments.as_ref().map(|store| {
            let read: &dyn fr_attachment::AttachmentRead = store.as_ref();
            read
        });
    let prepared = prepare_images(
        &options.messages,
        connection,
        &options.model,
        attachments,
        &access,
        options.signal.as_ref(),
    )
    .map_err(failure_of_prepare)?;
    let files_seam = dependencies.resolve_files.clone().unwrap_or_default();
    let store_clock = Arc::clone(&files_seam.now_ms);
    let store_view: &(dyn Fn() -> u64 + Sync) = &*store_clock;
    let store = DeepSeekFileStore::new(FileStoreOptions {
        index: files_seam.index,
        now: store_view,
        fetch: &*dependencies.fetch,
    });
    let activity = || watchdog.pulse();
    let file_connection = FileConnection {
        base_url: connection.base_url.clone(),
        headers: auth.headers.clone(),
    };
    let mut files = RequestFiles::new(
        &store,
        &file_connection,
        &connection.file_policy,
        connection.files_api_timeout_ms,
        options.signal.as_ref(),
        &activity,
    );
    let ctx = AttemptContext {
        dependencies,
        options: &options,
        connection,
        watchdog,
        auth,
        sender,
        access: &access,
        messages: &prepared.messages,
        versions: &prepared.versions,
    };
    attempt_loop(&ctx, &mut files)
}

/// The loop-invariant context of one request pipeline (the dsh `request`
/// locals every attempt shares).
pub(super) struct AttemptContext<'a> {
    pub(super) dependencies: &'a Dependencies,
    pub(super) options: &'a GenerateOptions,
    pub(super) connection: &'a ConnectionOptions,
    pub(super) watchdog: &'a IdleWatchdog,
    pub(super) auth: &'a RequestAuth,
    pub(super) sender: &'a ChunkSender,
    pub(super) access:
        &'a dyn Fn(&ImageAttachmentRef) -> Option<fr_llm::projection::ImageAttachmentAccess>,
    pub(super) messages: &'a [fr_llm::adapter::RequestMessage],
    pub(super) versions: &'a std::collections::HashMap<
        fr_wire::ids::AttachmentId,
        fr_attachment::request_image::RequestImageAttachment,
    >,
}

/// One attempt of the retry loop (dsh `request` loop body): the file-id
/// resolution with the inline fallback, serialization, request extensions,
/// the beta opt-ins, and the streaming POST.
pub(super) fn attempt_loop(
    ctx: &AttemptContext<'_>,
    files: &mut RequestFiles<'_>,
) -> Result<(), RequestFailure> {
    let mut inline = false;
    loop {
        if caller_aborted(ctx.options) {
            return Err(RequestFailure::Other("request aborted".to_owned()));
        }
        files.begin_attempt();
        let file_ids = if inline {
            None
        } else {
            match prepare_file_ids(ctx.messages, ctx.versions, files) {
                Ok(ids) => Some(ids),
                // The raw abort cause propagates unwrapped (dsh rethrows).
                Err(FileResolutionFailure::Abort(cause)) => {
                    return Err(failure_of_store(cause));
                }
                Err(FileResolutionFailure::Other(_unresolved)) => {
                    inline = true;
                    continue;
                }
            }
        };
        if inline {
            inline_images(ctx.messages, ctx.versions, ctx.connection)
                .map_err(RequestFailure::Llm)?;
        }
        let provider = ctx.options.provider.clone();
        let model = ctx.options.model.clone();
        let mut on_degrade = |reason: &str| {
            if let Some(report) = &ctx.dependencies.on_replay_degrade {
                report(&provider, &model, reason);
            }
        };
        let wire = serialize(
            ctx.options,
            ctx.connection,
            ctx.messages,
            ctx.versions,
            ctx.access,
            Some(&mut on_degrade),
            file_ids.as_ref(),
        )
        .map_err(RequestFailure::Llm)?;
        let body = serde_json::to_value(&wire)
            .map_err(|error| RequestFailure::Other(error.to_string()))?;
        let mut extensions = prepare_extensions(ctx.dependencies, ctx.options, &body)?;
        if caller_aborted(ctx.options) {
            return Err(RequestFailure::Other("request aborted".to_owned()));
        }
        let betas = request_betas(
            file_ids.as_ref().is_some_and(|ids| !ids.is_empty()),
            &wire.messages,
        );
        // Take the payload out in place: the outcome carries drop glue, so
        // a partial move out would poison the accept() call.
        let payload = std::mem::take(&mut extensions.payload);
        let response = post_messages(
            ctx.dependencies,
            ctx.auth,
            &betas,
            &ctx.connection.base_url,
            payload.into_bytes(),
        )?;
        if is_refused_redirect(response.status) {
            return Err(RequestFailure::Other("HTTP redirect refused".to_owned()));
        }
        if !(200..300).contains(&response.status) {
            let headers = response.headers.clone();
            handle_error_response(
                ctx.dependencies,
                files,
                response.status,
                response.body,
                headers,
            )?;
            continue;
        }
        extensions.accept();
        consume_response(
            ctx.dependencies,
            response.body,
            ctx.options,
            ctx.watchdog,
            ctx.sender,
            &response.headers,
        )?;
        return Ok(());
    }
}

/// Send one attempt's streaming POST with the dsh header order
/// (attribution, content-type, accept, auth, `anthropic-version`,
/// optional beta opt-ins) over the messages root.
pub(super) fn post_messages(
    dependencies: &Dependencies,
    auth: &RequestAuth,
    betas: &[&str],
    base_url: &str,
    body: Vec<u8>,
) -> Result<fr_net::http::HttpResponse, RequestFailure> {
    let mut headers: Vec<(String, String)> = Vec::new();
    for (name, value) in attribution_headers() {
        headers.push((name.to_owned(), value));
    }
    headers.push(("content-type".to_owned(), "application/json".to_owned()));
    headers.push(("accept".to_owned(), "text/event-stream".to_owned()));
    headers.extend(auth.headers.iter().cloned());
    headers.push(("anthropic-version".to_owned(), ANTHROPIC_VERSION.to_owned()));
    if !betas.is_empty() {
        headers.push(("anthropic-beta".to_owned(), betas.join(",")));
    }
    let url = format!("{}/messages", messages_api_root(base_url));
    dependencies
        .fetch
        .fetch(HttpRequest {
            method: HttpMethod::Post,
            url,
            headers,
            body: Some(body),
        })
        .map_err(|error| RequestFailure::Other(error.to_string()))
}

/// Classify one non-2xx Messages response (dsh `request` catch): try the
/// bounded stale-file retry first, then rebuild the provider failure with
/// its status, retry-after, request-id, and offload facts. `Ok(())` asks
/// the caller to retry the attempt loop.
pub(super) fn handle_error_response(
    dependencies: &Dependencies,
    files: &mut RequestFiles<'_>,
    status: u16,
    body: Box<dyn Read + Send>,
    headers: Vec<(String, String)>,
) -> Result<(), RequestFailure> {
    let text = read_response_text(body)?;
    let raw: serde_json::Value = serde_json::from_str(&text).unwrap_or(serde_json::Value::Null);
    let detail = provider_error_detail(&raw);
    match files.retry(&detail) {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(cause) => return Err(failure_of_store(cause)),
    }
    let lookup = move |name: &str| {
        headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.clone())
    };
    let failure = provider_error(&raw, Some(status), Some(&lookup), (dependencies.now_ms)());
    let message = files.error_message(status, failure.message(), &detail);
    let facts = failure.failure();
    let rebuilt = LlmError::from_failure(&fr_wire::Failure {
        message,
        ..facts.clone()
    })
    .and_then(|error| {
        error.with_trace_id(
            facts
                .trace_id
                .as_ref()
                .map(fr_wire::ProviderTraceId::as_str),
        )
    })
    .expect("provider failure facts satisfy the LlmError invariants");
    Err(RequestFailure::Llm(rebuilt))
}

/// Re-raises one attachment-store failure with its own code (dsh
/// `AttachmentError` escaping the adapter records its code on `turn/end`).
pub(super) fn attachment_failure(error: &fr_attachment::AttachmentError) -> LlmError {
    LlmError::from_static(error.message(), error.code())
}

pub(super) fn failure_of_prepare(error: PrepareImagesError) -> RequestFailure {
    match error {
        PrepareImagesError::Llm(error) => RequestFailure::Llm(error),
        PrepareImagesError::Attachment(error) => RequestFailure::Llm(attachment_failure(&error)),
    }
}

pub(super) fn failure_of_store(error: FileStoreError) -> RequestFailure {
    match error {
        FileStoreError::Llm(error) => RequestFailure::Llm(error),
        FileStoreError::Attachment(error) => RequestFailure::Llm(attachment_failure(&error)),
        FileStoreError::Index { message } => RequestFailure::Other(message),
    }
}

pub(super) fn caller_aborted(options: &GenerateOptions) -> bool {
    options.signal.as_ref().is_some_and(AbortSignal::is_aborted)
}

pub(super) fn read_response_text(body: Box<dyn Read + Send>) -> Result<String, RequestFailure> {
    let mut body = body;
    let mut bytes = Vec::new();
    body.read_to_end(&mut bytes)
        .map_err(|error| RequestFailure::Other(error.to_string()))?;
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

pub(super) fn static_error(message: &str, code: &str) -> LlmError {
    LlmError::try_new(message, code, None, None, None, None)
        .expect("static message and code satisfy the LlmError invariants")
}

pub(super) fn sse_failure(message: &str) -> LlmError {
    static_error(message, MALFORMED_RESPONSE_CODE)
}

pub(super) fn transport_wrapped() -> LlmError {
    static_error("DeepSeek Messages transport failed", TRANSPORT_CODE)
}
