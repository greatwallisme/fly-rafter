//! The C-ABI dylib plugin shell (PRD 4.5): the `fr-llm-deepseek` artifact
//! surface over the dougong dynamic channel.
//!
//! Kernel-family edge: this module is the only `dougong-abi` consumer; the
//! rest of the crate stays a plain rlib housing the provider behavior
//! (wire types, serialization, SSE translation, replay, credentials).
//!
//! The shell provides the `llm-deepseek` generation face (the provider
//! plugin's own generation hub, 18b Q7A) and registers the
//! `deepseek-official` route into the `llm` runtime at `setup` (the
//! channel-side registration protocol; the Invoker-face of dsh's
//! in-process `registerDeepSeekProvider`). The face serves the same
//! method table the fr-llm shell proxies through (the B2 generation
//! trio Q84-B2/Q85-C over this crate's own hub), and its pull-now
//! notification rides `llm/provider-chunk-ready` (the Q84-B2 payload
//! twin under the fr-own carrier name).

use crate::auth::PROVIDER;
use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};
use serde_json::Value;
use std::sync::Arc;

/// The injected service name this shell consumes (PRD :336 `inject llm`).
pub const INJECTED_SERVICE: &str = "llm";

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-llm-deepseek";

/// The generation-face service this shell provides (the runtime-registry
/// route target).
pub const FACE_SERVICE: &str = fr_wire::services::llm_deepseek::SERVICE_NAME;

/// The provider key the route registers under (the dsh base default
/// selection's provider value).
pub const PROVIDER_KEY: &str = fr_wire::services::llm_deepseek::PROVIDER_KEY;

/// Method selector: shell metadata echo (`{}`).
pub const METHOD_DESCRIBE: u32 = 1;

pub use fr_llm::generation::{
    METHOD_ABORT, METHOD_BEGIN, METHOD_DRAIN, METHOD_IMAGE_REQUEST_PRICING, METHOD_LIST_MODELS,
    METHOD_LIST_PROVIDERS, METHOD_PREPARE_CALL, METHOD_RELEASE, METHOD_RESOLVE_MODEL_INFO,
};

/// The descriptor the loader consumes: the `llm-deepseek` generation
/// face provided, the `llm` service injected over the dynamic channel
/// plus the two providers the access resolver reads (the dsh
/// `resolveAttachments` pair), no listeners in this slice. The version is
/// sourced from crate metadata so it cannot drift from the artifact.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-llm-deepseek\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"llm-deepseek\"],\"inject\":[\"llm\",\"attachments\",\"fs\"],\"listen\":{}}"
)
.as_bytes();

/// One copied host vtable with the synchronous require the access
/// resolver needs (callable from any adapter thread until `teardown`
/// returns; the same copied-vtable contract as the emit seam).
#[derive(Debug, Clone, Copy)]
struct AccessLink {
    host: HostExports,
}

// SAFETY: the ABI vtable contract states every entry is callable from any
// plugin thread, concurrently, with host-side panic containment; the copy
// stays valid until this activation's `teardown` returns.
unsafe impl Send for AccessLink {}
// SAFETY: sharing one copy only issues concurrent vtable calls, which the
// same contract explicitly allows.
unsafe impl Sync for AccessLink {}

impl AccessLink {
    /// Grants one committed target activation access to a provided
    /// service (the D31 registration primitive; no call, no buffer).
    fn grant(&self, target_service: &str, granted_service: &str) -> Result<(), String> {
        // SAFETY: the copied vtable is live until this activation's
        // `teardown` returns; both names are read-only byte strings for
        // the call.
        let status = unsafe {
            (self.host.grant)(
                self.host.host_handle,
                target_service.as_ptr(),
                target_service.len(),
                granted_service.as_ptr(),
                granted_service.len(),
            )
        };
        if status == dougong_abi::STATUS_OK {
            Ok(())
        } else {
            Err(format!("grant failed with host status {status}"))
        }
    }

    /// Performs one synchronous cross-plugin call (growable buffer
    /// protocol; `STATUS_CAPACITY` doubles up to the shared ceiling).
    fn require(&self, service: &str, method: u32, payload: &[u8]) -> Result<Vec<u8>, String> {
        let mut cap = fr_wire::outbound::INITIAL_REPLY_CAPACITY;
        loop {
            let mut buf = vec![0_u8; cap];
            let mut len = 0_usize;
            // SAFETY: the copied vtable is live until this activation's
            // `teardown` returns; buffers are caller-owned per the
            // export-table contract.
            let status = unsafe {
                (self.host.require)(
                    self.host.host_handle,
                    service.as_ptr(),
                    service.len(),
                    method,
                    payload.as_ptr(),
                    payload.len(),
                    buf.as_mut_ptr(),
                    buf.len(),
                    &raw mut len,
                )
            };
            if status == STATUS_CAPACITY {
                if cap >= fr_wire::outbound::MAX_REPLY_CAPACITY {
                    return Err(format!(
                        "reply still exceeds {} bytes",
                        fr_wire::outbound::MAX_REPLY_CAPACITY
                    ));
                }
                cap = cap.saturating_mul(2);
                continue;
            }
            buf.truncate(len);
            if status == STATUS_OK {
                return Ok(buf);
            }
            return Err(format!(
                "require {service}.{method} failed with host status {status}: {}",
                String::from_utf8_lossy(&buf)
            ));
        }
    }

    /// Resolves the provider path of one durable image reference through
    /// the `attachments` face; `None` when the backend declines (the dsh
    /// `imageHostPath` `undefined`).
    fn image_host_path(&self, reference: &fr_wire::ImageAttachmentRef) -> Option<String> {
        let payload = serde_json::json!({ "ref": reference });
        let bytes = serde_json::to_vec(&payload).ok()?;
        let reply = self
            .require(
                fr_wire::services::attachments::SERVICE_NAME,
                fr_wire::services::attachments::METHOD_IMAGE_HOST_PATH,
                &bytes,
            )
            .ok()?;
        let parsed: serde_json::Value = serde_json::from_slice(&reply).ok()?;
        parsed.get("path")?.as_str().map(str::to_owned)
    }
}

/// Builds the wire-backed execution-world access resolver (the dsh
/// adapter `imageAccess` closure: `resolveAttachments` + the runtime's
/// `resolveImageAccess`).
///
/// The runtime-registry slice installs the returned callback on the
/// adapter's [`crate::types::Dependencies`].
///
/// A failed lookup answers `None` — the dsh closure's `undefined` when a
/// provider is absent — keeping the no-path arm of the handle text and
/// the pricing text. The store-side invalid-reference refusal also lands
/// here (the callback type has no error channel), the one bounded
/// divergence from the dsh throw: the request still fails later at the
/// attachment read, with a different message.
#[must_use]
pub fn wire_image_access(
    host: HostExports,
    remote_world: bool,
) -> crate::types::ImageAccessCallback {
    let link = AccessLink { host };
    std::sync::Arc::new(move |reference: &fr_wire::ImageAttachmentRef| {
        if remote_world {
            return None;
        }
        let host_path = link.image_host_path(reference)?;
        let readonly_path = fr_llm::world_path::process_path_from_host_path(false, &host_path)?;
        Some(fr_llm::projection::ImageAttachmentAccess { readonly_path })
    })
}

/// Builds the wire-backed attachment read seam (the dsh
/// `ctx.get('attachments')` store resolution at request time).
///
/// The attachment plugin owns the normalization pipeline, so the adapter
/// never rebuilds it: one `readImageRequest` call carries the durable
/// reference and the route-chosen target, and the reply is decoded back
/// into the shared [`fr_attachment::request_image::RequestImageAttachment`]
/// shape. A transport or decode failure surfaces as an attachment error
/// on the request path (never a silent text downgrade).
#[must_use]
pub fn wire_attachment_read(host: HostExports) -> Arc<WireAttachmentRead> {
    Arc::new(WireAttachmentRead {
        link: AccessLink { host },
    })
}

/// The production [`fr_attachment::AttachmentRead`] over the wire.
pub struct WireAttachmentRead {
    link: AccessLink,
}

impl std::fmt::Debug for WireAttachmentRead {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("WireAttachmentRead").finish_non_exhaustive()
    }
}

impl fr_attachment::AttachmentRead for WireAttachmentRead {
    fn read_image_request(
        &self,
        reference: &fr_wire::ImageAttachmentRef,
        target: fr_llm::adapter::ImageRequestTarget,
        signal: Option<&fr_llm::adapter::AbortSignal>,
    ) -> Result<fr_attachment::request_image::RequestImageAttachment, fr_attachment::AttachmentError>
    {
        if signal.is_some_and(fr_llm::adapter::AbortSignal::is_aborted) {
            return Err(fr_attachment::AttachmentError::aborted());
        }
        let payload = serde_json::json!({
            "ref": reference,
            "target": {
                "width": target.width,
                "height": target.height,
                "maxImageBytes": target.max_image_bytes,
                "imageTargetBytes": target.image_target_bytes,
            },
        });
        let bytes = serde_json::to_vec(&payload).map_err(|error| {
            fr_attachment::AttachmentError::protocol(format!(
                "read-image-request encode failed: {error}"
            ))
        })?;
        let reply = self
            .link
            .require(
                fr_wire::services::attachments::SERVICE_NAME,
                fr_wire::services::attachments::METHOD_READ_IMAGE_REQUEST,
                &bytes,
            )
            .map_err(fr_attachment::AttachmentError::protocol)?;
        let document: serde_json::Value = serde_json::from_slice(&reply).map_err(|error| {
            fr_attachment::AttachmentError::protocol(format!(
                "read-image-request reply decode failed: {error}"
            ))
        })?;
        if document.get("attachmentError").is_some() {
            return Err(fr_attachment::AttachmentError::from_wire(&document));
        }
        decode_request_image(&document)
    }
}

/// Decodes one `readImageRequest` reply into the shared request-image
/// shape; every required field is checked so a partial reply cannot ride
/// as zero-sized image bytes.
fn decode_request_image(
    document: &serde_json::Value,
) -> Result<fr_attachment::request_image::RequestImageAttachment, fr_attachment::AttachmentError> {
    let text = |name: &str| {
        document
            .get(name)
            .and_then(serde_json::Value::as_str)
            .ok_or_else(|| {
                fr_attachment::AttachmentError::protocol(format!(
                    "read-image-request reply is missing {name}"
                ))
            })
    };
    let number = |name: &str| {
        document
            .get(name)
            .and_then(serde_json::Value::as_u64)
            .ok_or_else(|| {
                fr_attachment::AttachmentError::protocol(format!(
                    "read-image-request reply is missing {name}"
                ))
            })
    };
    let data = fr_wire::base64::decode_base64(text("data")?).map_err(|error| {
        fr_attachment::AttachmentError::protocol(format!(
            "read-image-request data decode failed: {error:?}"
        ))
    })?;
    let media_type: fr_wire::ImageMediaType = serde_json::from_value(
        document
            .get("mediaType")
            .cloned()
            .unwrap_or(serde_json::Value::Null),
    )
    .map_err(|error| {
        fr_attachment::AttachmentError::protocol(format!(
            "read-image-request mediaType decode failed: {error}"
        ))
    })?;
    let attachment: fr_wire::ImageAttachmentRef = serde_json::from_value(
        document
            .get("attachment")
            .cloned()
            .unwrap_or(serde_json::Value::Null),
    )
    .map_err(|error| {
        fr_attachment::AttachmentError::protocol(format!(
            "read-image-request attachment decode failed: {error}"
        ))
    })?;
    Ok(fr_attachment::request_image::RequestImageAttachment {
        variant_id: text("variantId")?.to_owned(),
        attachment,
        data,
        media_type,
        bytes: number("bytes")?,
        width: u32::try_from(number("width")?).map_err(|error| {
            fr_attachment::AttachmentError::protocol(format!(
                "read-image-request width out of range: {error}"
            ))
        })?,
        height: u32::try_from(number("height")?).map_err(|error| {
            fr_attachment::AttachmentError::protocol(format!(
                "read-image-request height out of range: {error}"
            ))
        })?,
        depth: fr_attachment::request_image::ImageSampleDepth::Uchar,
        space: fr_attachment::request_image::ImageColorSpace::Srgb,
        has_alpha: document
            .get("hasAlpha")
            .and_then(serde_json::Value::as_bool)
            .unwrap_or(false),
    })
}

/// Builds the wire-backed durable file path resolver (the dsh
/// `fileReadPath` closure: attachments `fileHostPath` + the fs face's
/// `processPathFromHostPath`).
///
/// The runtime-registry slice installs the returned callback on the
/// adapter's [`crate::types::Dependencies`].
///
/// Every failure answers `None` — the dsh closure's `undefined` — so the
/// file-consumption projection keeps the no-path handle arm and the
/// request never fails on resolution (dsh index.ts fileReadPath catch
/// arm).
#[must_use]
pub fn wire_file_read_path(
    host: HostExports,
    remote_world: bool,
) -> crate::types::FileReadPathCallback {
    let link = AccessLink { host };
    std::sync::Arc::new(move |reference: &fr_wire::FileAttachmentRef| {
        if remote_world {
            return None;
        }
        let payload = serde_json::json!({ "ref": reference });
        let bytes = serde_json::to_vec(&payload).ok()?;
        let reply = link
            .require(
                fr_wire::services::attachments::SERVICE_NAME,
                fr_wire::services::attachments::METHOD_FILE_HOST_PATH,
                &bytes,
            )
            .ok()?;
        let parsed: serde_json::Value = serde_json::from_slice(&reply).ok()?;
        let host_path = parsed.get("path")?.as_str()?;
        fr_llm::world_path::process_path_from_host_path(false, host_path)
    })
}

/// Serves one method invocation against the shell state: a pure
/// (JSON-in, JSON-out) function so the shell surface stays testable.
///
/// # Errors
///
/// Returns the failure the host surfaces as `STATUS_FAILED`.
pub fn dispatch(state: &ShellState, method: u32, payload: &[u8]) -> Result<Vec<u8>, ShellFailure> {
    match method {
        METHOD_DESCRIBE => {
            let _ = payload;
            Ok(serde_json::to_vec(&serde_json::json!({
                "name": PLUGIN_NAME,
                "injects": INJECTED_SERVICE,
                "abiVersion": ABI_VERSION,
            }))
            .unwrap_or_default())
        }
        METHOD_PREPARE_CALL
        | METHOD_BEGIN
        | METHOD_DRAIN
        | METHOD_ABORT
        | METHOD_RELEASE
        | METHOD_RESOLVE_MODEL_INFO
        | METHOD_IMAGE_REQUEST_PRICING
        | METHOD_LIST_PROVIDERS
        | METHOD_LIST_MODELS => {
            match fr_llm::generation::serve(&state.service, method, payload) {
                Ok(reply) => Ok(reply),
                Err(fr_llm::generation::ServiceError::Llm(failure)) => {
                    // The failure IS the reply body (STATUS_FAILED).
                    match serde_json::to_vec(&serde_json::json!({ "llmError": failure.failure() }))
                    {
                        Ok(body) => Err(ShellFailure::Llm(body)),
                        Err(error) => Err(ShellFailure::Text(error.to_string())),
                    }
                }
                Err(fr_llm::generation::ServiceError::Text(text)) => Err(ShellFailure::Text(text)),
            }
        }
        fr_wire::services::llm::METHOD_DISCOVER_MODELS => {
            // The face's discovery offer (W3-b; PRD 19.2 条 53): the
            // `llm` runtime routes the draft here when the directory row
            // binds this face. The namespace must match the binding; the
            // interrogation is synchronous (the read window bounds it).
            let request: Value = serde_json::from_slice(payload)
                .map_err(|error| ShellFailure::Text(format!("discover-models payload: {error}")))?;
            let settings_ns = request
                .get("settingsNs")
                .and_then(Value::as_str)
                .ok_or_else(|| {
                    ShellFailure::Text("discover-models payload requires settingsNs".to_owned())
                })?;
            let bound = state
                .discovery_settings_ns
                .lock()
                .map_err(|error| ShellFailure::Text(error.to_string()))?
                .clone();
            if bound.as_deref() != Some(settings_ns) {
                let message = format!("no model discovery is registered for \"{settings_ns}\"");
                return Err(ShellFailure::Llm(
                    serde_json::to_vec(&serde_json::json!({
                        "llmError": {
                            "message": message,
                            "code": "NO_DISCOVERY",
                        },
                    }))
                    .unwrap_or_default(),
                ));
            }
            let draft = request.get("request").cloned().unwrap_or(Value::Null);
            match crate::discovery::discover_models(&draft, fr_net::http::UreqFetch::shared()) {
                Ok(models) => Ok(serde_json::to_vec(&serde_json::json!({ "models": models }))
                    .unwrap_or_default()),
                Err(failure) => Err(ShellFailure::Llm(
                    serde_json::to_vec(&serde_json::json!({
                        "llmError": {
                            "message": failure.message(),
                            "code": failure.code(),
                        },
                    }))
                    .unwrap_or_default(),
                )),
            }
        }
        _ => Err(ShellFailure::Text(format!(
            "unknown fr-llm-deepseek method {method}"
        ))),
    }
}

/// The shell state: the generation face's own hub plus the copied emit
/// vtable whose notification seam publishes `llm/provider-chunk-ready`.
pub struct ShellState {
    service: fr_llm::generation::GenerationService,
    /// The settings namespace this face's discovery offer serves (the
    /// W3-b directory row binding; `None` keeps the quiet test state).
    discovery_settings_ns: std::sync::Mutex<Option<String>>,
}

impl ShellState {
    /// Assembles the state over one copied vtable (the emit seam; a null
    /// host keeps the quiet seam).
    #[must_use]
    pub fn new(host: Option<fr_llm::generation::EmitVtable>) -> Self {
        let notify = host.map_or_else(fr_llm::generation::quiet_notify, |vtable| {
            vtable.notify_seam_for_service(
                fr_wire::services::llm::EVENT_PROVIDER_CHUNK_READY,
                FACE_SERVICE,
            )
        });
        Self {
            service: fr_llm::generation::GenerationService::new(notify),
            discovery_settings_ns: std::sync::Mutex::new(None),
        }
    }

    /// Binds the face's discovery offer to one settings namespace (the
    /// W3-b setup arm; the routing fact the `llm` runtime's discover arm
    /// resolves through this face).
    ///
    /// # Panics
    /// The namespace lock being poisoned (a panicked prior holder; the
    /// binding is an activation-time write).
    pub fn bind_discovery_settings_ns(&self, settings_ns: &str) {
        *self
            .discovery_settings_ns
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(settings_ns.to_owned());
    }

    /// The hosted service (tests register the crate's adapter and drive
    /// the trio; production registers the adapter in `setup`).
    #[must_use]
    pub const fn service(&self) -> &fr_llm::generation::GenerationService {
        &self.service
    }

    /// Registers the crate's production adapter into the face hub under
    /// the `deepseek-official` route key (the in-process registration
    /// seam; the channel-side `llm` registration is the caller's).
    fn register_production_adapter(
        &self,
        host: HostExports,
        row: &RowConfig,
    ) -> Result<(), String> {
        let dependencies = production_dependencies(host, row)?;
        let adapter = std::sync::Arc::new(crate::adapter::DeepSeekAdapter::new(dependencies));
        self.service.register_source(
            PROVIDER_KEY,
            std::sync::Arc::new(fr_llm::generation::AdapterSource::new(adapter)),
        );
        Ok(())
    }
}

/// Announces the route to the `llm` runtime (the runtime-registry
/// registration; the caller runs inside `setup`, where the injected
/// `llm` service is committed by the activation gating).
///
/// # Errors
///
/// The require failure text (a refused route fails the activation
/// loudly instead of booting a face the runtime cannot find).
fn require_route(link: &AccessLink) -> Result<(), String> {
    let payload = serde_json::json!({
        "provider": PROVIDER_KEY,
        "service": FACE_SERVICE,
    });
    let bytes = serde_json::to_vec(&payload)
        .map_err(|error| format!("fr-llm-deepseek: route encode failed: {error}"))?;
    link.require(
        INJECTED_SERVICE,
        fr_wire::services::llm::METHOD_REGISTER_ROUTE,
        &bytes,
    )?;
    // The channel-side completion of the registration protocol (the Q7A
    // mechanism; the first real generation caught the gate): fr-llm's
    // proxy worker requires this face by the REGISTERED name, which no
    // static inject list can declare ahead of time — the D31 grant hands
    // the committed 'llm' activation runtime access to this service (the
    // fr-tools-builtin section grant's identical judgment). The timing
    // holds: this crate injects 'llm', so the target commits first, and
    // the worker requires only when a generation begins.
    link.grant(fr_wire::services::llm::SERVICE_NAME, FACE_SERVICE)
        .map_err(|error| format!("fr-llm-deepseek: llm grant failed: {error}"))?;
    Ok(())
}

/// Builds the production dependency set: env-resolved connection facts
/// resolved once at activation (a malformed `$DEEPSEEK_BASE_URL` fails
/// the activation loudly, fail-closed), the env-resolved API key per
/// request, the production ureq transport, and the wire-backed image
/// access resolver.
///
/// # Errors
///
/// The connection-resolution diagnostic (a plain `String`, the dsh
/// `resolveConnection` twin).
fn production_dependencies(
    host: HostExports,
    row: &RowConfig,
) -> Result<crate::types::Dependencies, String> {
    // The row's `base-url` outranks the ambient `$DEEPSEEK_BASE_URL`,
    // which outranks the public endpoint (the resolver's own ladder).
    let ambient_base_url = fr_config::process::var(crate::config::BASE_URL_ENV).ok();
    let options = crate::config::ConfigOptions {
        base_url: row.base_url.clone(),
        models_timeout_ms: row.models_timeout_ms,
        models_max_age_ms: row.models_max_age_ms,
        ..crate::config::ConfigOptions::default()
    };
    let connection = std::sync::Arc::new(crate::config::resolve_adapter_options(
        &options,
        ambient_base_url.as_deref(),
    )?);
    let api_key_env = row.api_key_env.clone();
    let (remote_world, backend_error) =
        fr_llm::world_path::fetch_remote_world_fail_closed(|service, method, payload| {
            AccessLink { host }.require(service, method, payload)
        });
    if let Some(error) = backend_error {
        eprintln!("fr-llm-deepseek: {error}; treating the execution world as remote (no-path)");
    }
    let auth_link = AccessLink { host };
    let mut dependencies = crate::types::Dependencies::new(
        std::sync::Arc::new(move || (*connection).clone()),
        std::sync::Arc::new(move |_connection: &crate::types::ConnectionOptions| {
            // The 36f resolution chain: the managed store first (keyed by
            // the row's `api-key-env`), the ambient launch environment as
            // the fallback arm.
            let resolved = fr_credentials::resolve_credential(
                |service, method, payload| auth_link.require(service, method, payload),
                &api_key_env,
            )
            .or_else(|| fr_config::process::var(&api_key_env).ok());
            crate::auth::resolve_api_key(resolved.as_deref(), &api_key_env).map(|key| {
                crate::types::RequestAuth {
                    headers: vec![(crate::auth::API_KEY_HEADER.to_owned(), key)],
                    on_request_error: None,
                }
            })
        }),
        std::sync::Arc::new(fr_net::http::UreqFetch::new()),
    );
    dependencies.image_access = Some(wire_image_access(host, remote_world));
    // The durable image seam (dsh `resolveAttachments`): the adapter's
    // image preparation reads request versions through the attachments
    // service; without this the route's vision models still refuse every
    // image as "requires a vision model and attachment service".
    dependencies.attachments = Some(wire_attachment_read(host));
    dependencies.file_read_path = Some(wire_file_read_path(host, remote_world));
    wire_listing_cache(&mut dependencies);
    Ok(dependencies)
}

/// Wires the model-listing cache into the dependency callbacks (dsh
/// `createModelListingCache` + `registerDeepSeekProvider`): the base options
/// stay unmerged; `options` reads the current listing, `connect` waits for
/// the first load, and `discover_models` projects the listed catalog.
fn wire_listing_cache(dependencies: &mut crate::types::Dependencies) {
    let catalog_connection = std::sync::Arc::new((dependencies.options)());
    // The model-listing cache (dsh `ModelListingCache`): one credential-scoped
    // `/models` listing with first-use wait, automatic background refresh,
    // and last-known-good retention. The cache lives as long as the
    // dependencies that hold its closures; dropping them stops the refresher.
    let cache = {
        let connection = std::sync::Arc::clone(&catalog_connection);
        let resolve_auth = std::sync::Arc::clone(&dependencies.resolve_auth);
        let connection_for_auth = std::sync::Arc::clone(&catalog_connection);
        let now_ms = std::sync::Arc::clone(&dependencies.now_ms);
        crate::listing_cache::ModelListingCache::new(crate::listing_cache::ListingDependencies {
            settings: std::sync::Arc::new(move || {
                crate::listing::model_listing_url(&connection.base_url).map(|url| {
                    crate::listing_cache::ListingSettings {
                        url,
                        timeout_ms: connection.models_timeout_ms,
                        max_age_ms: connection.models_max_age_ms,
                    }
                })
            }),
            credential: std::sync::Arc::new(move |_url| {
                resolve_auth(&connection_for_auth)
                    .ok()
                    .map(|auth| auth.headers)
            }),
            load: crate::listing_cache::fetch_loader(std::sync::Arc::clone(&dependencies.fetch)),
            now_ms: std::sync::Arc::new(move || u64::try_from((*now_ms)()).unwrap_or(0)),
            info: std::sync::Arc::new(|message| eprintln!("fr-llm-deepseek: {message}")),
            warn: std::sync::Arc::new(|message| eprintln!("fr-llm-deepseek: {message}")),
            changed: std::sync::Arc::new(|| {}),
        })
    };
    let base_options = std::sync::Arc::clone(&dependencies.options);
    let merged_connection =
        |connection: &mut crate::types::ConnectionOptions,
         listing: Option<&crate::listing::ModelListing>| {
            connection.models = crate::listed_catalog::resolve_listed_catalog(
                listing,
                &connection.models,
                connection.max_tokens,
            );
        };
    {
        let base_options = std::sync::Arc::clone(&base_options);
        let cache = std::sync::Arc::clone(&cache);
        dependencies.options = std::sync::Arc::new(move || {
            let mut connection = base_options();
            merged_connection(&mut connection, cache.current().listing.as_ref());
            connection
        });
    }
    {
        let base_options = std::sync::Arc::clone(&base_options);
        let cache = std::sync::Arc::clone(&cache);
        dependencies.connect = Some(std::sync::Arc::new(move || {
            let mut connection = base_options();
            // Exact-model lookups and prepared calls await the first listing
            // load (dsh `connect`); `options` stays non-blocking.
            let view = cache.view();
            merged_connection(&mut connection, view.listing.as_ref());
            Ok(connection)
        }));
    }
    // The advisory catalog (the dsh `llm-deepseek-api-key` `discoverModels`):
    // the listed catalog projected through `catalogModelInfo`, which the
    // runtime's `llm#listModels` then answers. Without this the runtime
    // advertises no DeepSeek entry, so `session/modelCatalog` and the browser
    // `/model` menu stay empty even though the route serves turns.
    {
        let base_options = std::sync::Arc::clone(&base_options);
        let cache = std::sync::Arc::clone(&cache);
        dependencies.discover_models = Some(std::sync::Arc::new(move |provider: &str| {
            let mut connection = base_options();
            let view = cache.view();
            merged_connection(&mut connection, view.listing.as_ref());
            connection
                .models
                .iter()
                .map(|model| crate::model_info::catalog_model_info(provider, model))
                .collect()
        }));
    }
}

/// One activation row's config (dsh `static Config`): the connection facts
/// the adapter resolves once at activation.
///
/// Absent keys keep the pre-channel behaviour: `base-url` falls back to
/// `$DEEPSEEK_BASE_URL` then the public endpoint, and `api-key-env` falls
/// back to `DEEPSEEK_API_KEY`. A row that names either key outranks those
/// fallbacks (PRD 6.1/6.3). `provider`, `model` and `reasoning-effort`
/// ride the model-selection facts document, not this reader.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RowConfig {
    base_url: Option<String>,
    api_key_env: String,
    models_timeout_ms: Option<u64>,
    models_max_age_ms: Option<u64>,
}

impl Default for RowConfig {
    fn default() -> Self {
        Self {
            base_url: None,
            api_key_env: crate::auth::DEFAULT_API_KEY_ENV.to_owned(),
            models_timeout_ms: None,
            models_max_age_ms: None,
        }
    }
}

impl RowConfig {
    /// Parses the ABI v7 config bytes; absent, empty, or JSON `null`
    /// yields the environment defaults. Unknown keys are ignored (the
    /// assembly rail owns the closed-object gate).
    fn parse(bytes: &[u8]) -> Result<Self, String> {
        let value: serde_json::Value = if bytes.is_empty() {
            serde_json::Value::Null
        } else {
            serde_json::from_slice(bytes)
                .map_err(|error| format!("fr-llm-deepseek config: {error}"))?
        };
        if value.is_null() {
            return Ok(Self::default());
        }
        let base_url = match value.get("base-url") {
            None | Some(serde_json::Value::Null) => None,
            Some(serde_json::Value::String(url)) => Some(url.clone()),
            Some(_) => {
                return Err("fr-llm-deepseek config: base-url must be a string".to_owned());
            }
        };
        let api_key_env = match value.get("api-key-env") {
            None | Some(serde_json::Value::Null) => crate::auth::DEFAULT_API_KEY_ENV.to_owned(),
            Some(serde_json::Value::String(name)) if !name.is_empty() => name.clone(),
            Some(_) => {
                return Err(
                    "fr-llm-deepseek config: api-key-env must be a non-empty string".to_owned(),
                );
            }
        };
        let optional_integer = |key: &str| -> Result<Option<u64>, String> {
            match value.get(key) {
                None | Some(serde_json::Value::Null) => Ok(None),
                Some(serde_json::Value::Number(number)) => {
                    number.as_u64().map(Some).ok_or_else(|| {
                        format!("fr-llm-deepseek config: {key} must be a non-negative integer")
                    })
                }
                Some(_) => Err(format!(
                    "fr-llm-deepseek config: {key} must be a non-negative integer"
                )),
            }
        };
        Ok(Self {
            base_url,
            api_key_env,
            models_timeout_ms: optional_integer("models-timeout-ms")?,
            models_max_age_ms: optional_integer("models-max-age-ms")?,
        })
    }
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState")
            .field("service", &self.service)
            .field(
                "discoveryNs",
                &self
                    .discovery_settings_ns
                    .lock()
                    .is_ok_and(|ns| ns.is_some()),
            )
            .finish()
    }
}

/// One failed method call: `Llm` carries the taxonomy document the shell
/// replies as the `STATUS_FAILED` body verbatim; `Text` failures wrap as
/// `{"error": ...}`.
#[derive(Debug)]
pub enum ShellFailure {
    /// The `{"llmError": ...}` document (already JSON bytes).
    Llm(Vec<u8>),
    /// A fabric protocol failure.
    Text(String),
}

unsafe extern "C" fn plugin_name(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: the host guarantees a `cap`-sized out-buffer and a writable
    // `len` slot (export-table contract).
    if unsafe { write_out(PLUGIN_NAME.as_bytes(), out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

unsafe extern "C" fn descriptor(out: *mut u8, cap: usize, len: *mut usize) -> i32 {
    // SAFETY: same host buffer contract as `plugin_name`.
    if unsafe { write_out(DESCRIPTOR, out, cap, len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

// ABI v3 hands the outbound `HostExports` vtable here. The generation
// hub's workers publish `llm/chunk-ready` through a copy of it (the
// outbound.rs judgment: the copy stays valid until this activation's
// `teardown` returns, and the hub joins every worker before then).
unsafe extern "C" fn setup(
    host: *const HostExports,
    config: *const u8,
    config_len: usize,
) -> *mut std::os::raw::c_void {
    let config_bytes: &[u8] = if config.is_null() {
        b"null"
    } else {
        // SAFETY: the activation contract keeps `config` readable
        // for this call; absent config arrives as null.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let config_value: serde_json::Value = match serde_json::from_slice(config_bytes) {
        Ok(value) => value,
        Err(_) => return std::ptr::null_mut(),
    };
    if fr_schema::validate_plugin_config("fr-llm-deepseek", &config_value).is_err() {
        return std::ptr::null_mut();
    }
    let Ok(row) = RowConfig::parse(config_bytes) else {
        // A row the rail accepts but the reader cannot honour declines
        // the activation fail-closed.
        return std::ptr::null_mut();
    };
    let emit = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(fr_llm::generation::EmitVtable::new(unsafe { *host }))
    };
    let state = ShellState::new(emit);
    if host.is_null() {
        // No host: no runtime to register into (the unit-test shell).
        return Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>();
    }
    // SAFETY: non-null by the arm above; the copy is the sanctioned pattern.
    let copied = unsafe { *host };
    if let Err(error) = state.register_production_adapter(copied, &row) {
        report_setup_failure(&error);
        return std::ptr::null_mut();
    }
    let link = AccessLink { host: copied };
    if let Err(error) = require_route(&link) {
        report_setup_failure(&error);
        return std::ptr::null_mut();
    }
    if let Err(error) = register_directory(&link) {
        report_setup_failure(&error);
        return std::ptr::null_mut();
    }
    // The face's discovery binding (the routing fact the `llm` runtime's
    // discover arm resolves through the registered route).
    state.bind_discovery_settings_ns("llm-primary");
    Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>()
}

/// Registers the settings-page directory slice over the committed `llm`
/// runtime (W3-b; PRD 19.2 条 53): the single `DeepSeek` directory entry
/// (the dsh `llm-deepseek-api-key` directory row verbatim). The
/// model-discovery offer needs no registration call: the `llm` runtime's
/// discover arm routes draft interrogations **back** to the provider face
/// service that owns the route (the face's own discovery method), so the
/// offer is implicit in the route registration — the fr shape of the dsh
/// `registerModelDiscovery` closure, whose in-process callback cannot
/// cross the dylib boundary.
fn register_directory(link: &AccessLink) -> Result<(), String> {
    let directory = serde_json::json!({
        "providers": [{
            "provider": PROVIDER,
            "displayName": "DeepSeek",
            "settingsNs": "llm-primary",
            "settingsPath": [],
        }],
    });
    let payload = serde_json::to_vec(&directory)
        .map_err(|error| format!("directory encode failed: {error}"))?;
    link.require(
        INJECTED_SERVICE,
        fr_wire::services::llm::METHOD_REGISTER_DIRECTORY,
        &payload,
    )
    .map(|_| ())
    .map_err(|detail| format!("directory register failed: {detail}"))
}

/// Prints one single-line activation failure (the stderr face; the boot
/// diagnostics surface it in the loader's activation report).
fn report_setup_failure(error: &str) {
    eprintln!("fr-llm-deepseek: activation failed: {error}");
}

unsafe extern "C" fn call(
    handle: *mut std::os::raw::c_void,
    method: u32,
    in_data: *const u8,
    in_len: usize,
    out: *mut u8,
    cap: usize,
    out_len: *mut usize,
) -> i32 {
    if handle.is_null() {
        return STATUS_FAILED;
    }
    // The host contract delivers `in_data` valid for `in_len` readable
    // bytes; an empty payload arrives as null/0 and never dereferences the
    // pointer, which `from_raw_parts` requires non-null even for a
    // zero-length slice.
    let payload: &[u8] = if in_len == 0 || in_data.is_null() {
        &[]
    } else {
        // SAFETY: `in_len` is nonzero and `in_data` non-null here, valid for
        // `in_len` readable bytes per the host contract.
        unsafe { fr_host_link::read_host_slice(in_data, in_len) }
    };
    // SAFETY: the handle was produced by `setup` and is valid until the
    // matching `teardown`, which the host never overlaps with a call.
    let state = unsafe { &*(handle.cast::<ShellState>()) };
    let reply = match dispatch(state, method, payload) {
        Ok(reply) => reply,
        Err(ShellFailure::Llm(body)) => {
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(&body, out, cap, out_len) };
            return STATUS_FAILED;
        }
        Err(ShellFailure::Text(message)) => {
            let body = serde_json::json!({ "error": message }).to_string();
            // SAFETY: host buffer contract.
            let _ = unsafe { write_out(body.as_bytes(), out, cap, out_len) };
            return STATUS_FAILED;
        }
    };
    // SAFETY: host buffer contract.
    if unsafe { write_out(&reply, out, cap, out_len) } {
        STATUS_OK
    } else {
        STATUS_CAPACITY
    }
}

const unsafe extern "C" fn on_event(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _mode: u32,
    _in_data: *const u8,
    _in_len: usize,
    _next_available: u32,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    // No listeners are declared; the descriptor's listen map stays empty,
    // so the host never routes events here.
    STATUS_FAILED
}

const unsafe extern "C" fn on_next(
    _handle: *mut std::os::raw::c_void,
    _event: u32,
    _chain_status: i32,
    _data: *const u8,
    _len: usize,
    _out: *mut u8,
    _cap: usize,
    _out_len: *mut usize,
) -> i32 {
    STATUS_FAILED
}

unsafe extern "C" fn teardown(handle: *mut std::os::raw::c_void) {
    if handle.is_null() {
        return;
    }
    // Join every hub worker before the vtable lifetime ends (the dylib
    // thread discipline), then reclaim the state.
    // SAFETY: the handle was produced by `setup` and torn down exactly once.
    let state = unsafe { Box::from_raw(handle.cast::<ShellState>()) };
    state.service.shutdown();
}

/// Export table for the fr-llm dylib artifact; the host resolves this
/// symbol by name at load time.
#[unsafe(no_mangle)]
pub static DOUGONG_PLUGIN_EXPORTS: PluginExports = PluginExports {
    abi_version: ABI_VERSION,
    name: plugin_name,
    descriptor,
    setup,
    call,
    on_event,
    on_next,
    teardown,
};

#[cfg(test)]
mod tests {
    use super::{METHOD_BEGIN, METHOD_DESCRIBE, PLUGIN_NAME, RowConfig, ShellState, dispatch};
    use dougong_abi::{HostExports, STATUS_CAPACITY, STATUS_OK, write_out};
    use std::sync::Mutex;

    /// A fake host whose require face routes scripted replies per service
    /// (the access resolver's two faces answer differently).
    struct AccessHost {
        replies: Mutex<std::collections::HashMap<String, Vec<u8>>>,
    }

    impl AccessHost {
        fn handle(&self) -> *mut std::os::raw::c_void {
            std::ptr::from_ref(self)
                .cast::<std::ffi::c_void>()
                .cast_mut()
        }
    }

    /// Builds an access host answering every require for `service` with
    /// the given JSON body.
    fn access_host(attachments_reply: String, fs_reply: String) -> HostExports {
        let mut replies = std::collections::HashMap::new();
        replies.insert(
            fr_wire::services::attachments::SERVICE_NAME.to_owned(),
            attachments_reply.into_bytes(),
        );
        replies.insert(
            fr_wire::services::fs::SERVICE_NAME.to_owned(),
            fs_reply.into_bytes(),
        );
        let host = Box::leak(Box::new(AccessHost {
            replies: Mutex::new(replies),
        }));
        HostExports {
            host_handle: host.handle(),
            require: routed_require,
            grant: failed_grant,
            emit: failed_emit,
            dispatch: failed_dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        }
    }

    /// The wire-backed attachment read seam (dsh
    /// `ctx.get('attachments')`): the request carries the durable reference plus the route target, and the reply rebuilds the shared
    /// request-image shape without any provider-side normalization.
    #[test]
    fn wire_attachment_read_projects_the_route_target() {
        let body = serde_json::json!({
            "variantId": format!("sha256:{}", "ab".repeat(32)),
            "attachment": {
                "attachmentId": format!("sha256:{}", "cd".repeat(32)),
                "mediaType": "image/png",
                "bytes": 8,
                "width": 4,
                "height": 3,
            },
            "data": fr_wire::base64::encode_base64(b"PNG-REQUEST"),
            "mediaType": "image/png",
            "bytes": 8,
            "width": 4,
            "height": 3,
            "hasAlpha": false,
        })
        .to_string();
        let host = access_host(body, "{}".to_owned());
        let read = super::wire_attachment_read(host);
        let reference: fr_wire::ImageAttachmentRef = serde_json::from_value(serde_json::json!({
            "attachmentId": format!("sha256:{}", "cd".repeat(32)),
            "mediaType": "image/png",
            "bytes": 8,
            "width": 4,
            "height": 3,
        }))
        .expect("reference");
        let version = fr_attachment::AttachmentRead::read_image_request(
            read.as_ref(),
            &reference,
            fr_llm::adapter::ImageRequestTarget {
                width: 4,
                height: 3,
                max_image_bytes: 1024,
                image_target_bytes: 1024,
            },
            None,
        )
        .expect("the request projects");
        assert!(version.variant_id.starts_with("sha256:"));
        assert_eq!(version.data, b"PNG-REQUEST");
        assert_eq!(version.media_type, fr_wire::ImageMediaType::Png);
        assert_eq!((version.width, version.height), (4, 3));
    }

    /// A host whose every require fails (the absent-provider degrade).
    fn dead_host() -> HostExports {
        let host = Box::leak(Box::new(AccessHost {
            replies: Mutex::new(std::collections::HashMap::new()),
        }));
        HostExports {
            host_handle: host.handle(),
            require: routed_require,
            grant: failed_grant,
            emit: failed_emit,
            dispatch: failed_dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        }
    }

    /// The require double: routes to the scripted per-service reply with
    /// the buffer protocol.
    ///
    /// # Safety
    ///
    /// The fake vtable's own contract — the handle is the leaked
    /// `AccessHost` the test set, name buffers are valid for their
    /// lengths, and the out buffer is caller-owned per the export-table
    /// contract.
    unsafe extern "C" fn routed_require(
        host: *mut std::os::raw::c_void,
        service: *const u8,
        service_len: usize,
        _method: u32,
        _in_data: *const u8,
        _in_len: usize,
        out: *mut u8,
        cap: usize,
        out_len: *mut usize,
    ) -> i32 {
        // SAFETY: the handle is the leaked `AccessHost` the test set.
        let host = unsafe { &*host.cast::<AccessHost>() };
        // SAFETY: the name buffer is valid for `service_len` per the
        // vtable contract.
        let service = unsafe {
            String::from_utf8_lossy(fr_host_link::read_host_slice(service, service_len))
                .into_owned()
        };
        let reply = host
            .replies
            .lock()
            .expect("lock")
            .get(&service)
            .cloned()
            .unwrap_or_default();
        // SAFETY: caller-owned out-buffer contract.
        if unsafe { write_out(&reply, out, cap, out_len) } {
            STATUS_OK
        } else {
            STATUS_CAPACITY
        }
    }

    unsafe extern "C" fn failed_grant(
        _host: *mut std::os::raw::c_void,
        _target: *const u8,
        _target_len: usize,
        _granted: *const u8,
        _granted_len: usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }

    unsafe extern "C" fn failed_emit(
        _host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        _payload: *const u8,
        _payload_len: usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }

    unsafe extern "C" fn failed_dispatch(
        _host: *mut std::ffi::c_void,
        _event: *const u8,
        _event_len: usize,
        _mode: u32,
        _payload: *const u8,
        _payload_len: usize,
        _out_buf: *mut u8,
        _cap: usize,
        _out_len: *mut usize,
    ) -> i32 {
        dougong_abi::STATUS_FAILED
    }

    #[test]
    fn describe_reports_the_shell_metadata() {
        let state = ShellState::new(None);
        let reply = dispatch(&state, METHOD_DESCRIBE, b"{}").expect("describe");
        let reply: serde_json::Value = serde_json::from_slice(&reply).expect("json");
        assert_eq!(reply["name"], PLUGIN_NAME);
        assert_eq!(reply["injects"], "llm");
        assert_eq!(reply["abiVersion"], dougong_abi::ABI_VERSION);
    }

    #[test]
    fn unknown_methods_fail_with_text() {
        let state = ShellState::new(None);
        assert!(matches!(
            dispatch(&state, 9, b"{}").expect_err("unknown method"),
            super::ShellFailure::Text(ref text) if text.contains("unknown fr-llm-deepseek method 9")
        ));
    }

    /// The trio reaches the shared hub through this shell's dispatch:
    /// an unregistered route replies the `llmError` document (the
    /// fr-llm shell judgment).
    #[test]
    fn begin_without_a_route_replies_the_llm_error_document() {
        let state = ShellState::new(None);
        let begin = br#"{"request":{"provider":"missing","model":"m","messages":[]}}"#;
        let body = match dispatch(&state, METHOD_BEGIN, begin).expect_err("llm failure") {
            super::ShellFailure::Llm(body) => body,
            super::ShellFailure::Text(_) => panic!("expected the llm error document"),
        };
        let parsed: serde_json::Value = serde_json::from_slice(&body).expect("error json");
        assert_eq!(parsed["llmError"]["code"], "NO_ADAPTER");
    }

    #[test]
    fn descriptor_declares_the_injected_service() {
        // Parses the shipped `DESCRIPTOR` constant itself, so any drift (for
        // example a stale embedded version) fails this test.
        let parsed: serde_json::Value = serde_json::from_slice(super::DESCRIPTOR).expect("json");
        assert_eq!(parsed["name"], PLUGIN_NAME);
        assert_eq!(parsed["version"], env!("CARGO_PKG_VERSION"));
        assert_eq!(parsed["provide"], serde_json::json!(["llm-deepseek"]));
        assert_eq!(
            parsed["inject"],
            serde_json::json!(["llm", "attachments", "fs"])
        );
        assert_eq!(parsed["listen"], serde_json::json!({}));
    }

    /// The access resolver walks attachments + the pure local mapping and
    /// answers `None` on each absent arm (the dsh closure's `undefined`
    /// pair); a remote world keeps `None` without any require.
    #[test]
    fn wire_image_access_resolves_through_attachments_and_local_mapping() {
        let reference: fr_wire::ImageAttachmentRef = serde_json::from_value(serde_json::json!({
            "attachmentId": "sha256:abc",
            "mediaType": "image/png",
            "bytes": 128,
            "width": 2,
            "height": 2,
        }))
        .expect("reference");
        let host = super::tests::access_host(
            // The attachments face answers the stored host path.
            serde_json::json!({ "path": "/host/objects/ab/abc.png" }).to_string(),
            "{}".to_owned(),
        );
        let access = super::wire_image_access(host, false);
        let resolved = access(&reference).expect("resolves");
        assert_eq!(resolved.readonly_path, "/host/objects/ab/abc.png");

        // The remote execution world never maps host paths.
        let host = super::tests::access_host(
            serde_json::json!({ "path": "/host/objects/ab/abc.png" }).to_string(),
            "{}".to_owned(),
        );
        let access = super::wire_image_access(host, true);
        assert!(access(&reference).is_none(), "remote world is no-path");

        // The attachments face answering null keeps the no-path arm.
        let host = super::tests::access_host(
            serde_json::json!({ "path": null }).to_string(),
            "{}".to_owned(),
        );
        let access = super::wire_image_access(host, false);
        assert!(access(&reference).is_none(), "null path is the absent arm");

        // A transport failure keeps the no-path arm too (the vtable-free
        // link fails every require).
        let access = super::wire_image_access(super::tests::dead_host(), false);
        assert!(access(&reference).is_none(), "transport failure is absent");
    }

    /// The 36f resolution chain: the managed store wins over the ambient
    /// environment; the absent service falls back to it (spec: 三
    /// provider api-key 解析经 store).
    #[test]
    fn credential_store_resolution_wins_over_the_environment() {
        let mut replies = std::collections::HashMap::new();
        replies.insert(
            fr_wire::services::credentials::SERVICE_NAME.to_owned(),
            serde_json::json!({"value": "sk-store", "source": "file"})
                .to_string()
                .into_bytes(),
        );
        let host = Box::leak(Box::new(AccessHost {
            replies: Mutex::new(replies),
        }));
        let host = HostExports {
            host_handle: host.handle(),
            require: routed_require,
            grant: failed_grant,
            emit: failed_emit,
            dispatch: failed_dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let connection =
            crate::config::resolve_adapter_options(&crate::config::ConfigOptions::default(), None)
                .expect("connection options");

        // The ambient environment carries a different value; the store
        // must win.
        // SAFETY: the harness serializes tests; the variable is restored
        // before the test ends.
        unsafe { std::env::set_var(crate::auth::DEFAULT_API_KEY_ENV, "sk-ambient") };
        let dependencies = super::production_dependencies(host, &RowConfig::default())
            .expect("production dependencies");
        let auth = (dependencies.resolve_auth)(&connection).expect("auth resolves");
        assert_eq!(
            auth.headers[0].1, "sk-store",
            "the managed store outranks the ambient environment"
        );

        // The absent service (every require fails) falls back to the
        // ambient environment.
        let dependencies =
            super::production_dependencies(super::tests::dead_host(), &RowConfig::default())
                .expect("production dependencies");
        let auth = (dependencies.resolve_auth)(&connection).expect("auth resolves");
        assert_eq!(
            auth.headers[0].1, "sk-ambient",
            "the absent service falls back to the ambient environment"
        );
        // SAFETY: same single-threaded test context as the set above.
        unsafe { std::env::remove_var(crate::auth::DEFAULT_API_KEY_ENV) };
    }
    /// The activation row outranks the ambient environment on both keys.
    /// The regression this pins: the shell validated the row and then
    /// resolved the connection from the environment alone, so a user's
    /// `base-url` never reached the adapter.
    #[test]
    fn the_row_config_outranks_the_ambient_environment() {
        let row = RowConfig::parse(
            br#"{"base-url":"https://gateway.example/v1","api-key-env":"MY_ROUTE_KEY"}"#,
        )
        .expect("row config");
        // Drive the wiring under test: the dependencies' own connection
        // closure must carry the row's base URL, not the ambient one.
        // SAFETY: the harness serializes tests; the variable is removed
        // before the test ends.
        unsafe { std::env::set_var(crate::config::BASE_URL_ENV, "https://ambient.example/v1") };
        let host = super::tests::dead_host();
        let dependencies = super::production_dependencies(host, &row).expect("dependencies");
        let connection = (dependencies.options)();
        // SAFETY: same single-threaded test context as the set above.
        unsafe { std::env::remove_var(crate::config::BASE_URL_ENV) };
        assert_eq!(
            connection.base_url, "https://gateway.example/v1",
            "the row outranks the ambient base URL"
        );
        // SAFETY: the harness serializes tests; the variable is removed
        // before the test ends.
        unsafe { std::env::set_var("MY_ROUTE_KEY", "sk-row") };
        let auth = (dependencies.resolve_auth)(&connection).expect("auth resolves");
        assert_eq!(
            auth.headers[0].1, "sk-row",
            "the row's api-key-env names the credential"
        );
        // SAFETY: same single-threaded test context as the set above.
        unsafe { std::env::remove_var("MY_ROUTE_KEY") };
    }

    /// The advisory catalog must answer the route's declared models (the dsh
    /// `llm-deepseek-api-key` `discoverModels`): without this wiring the
    /// runtime advertises no `DeepSeek` entry, so `session/modelCatalog` and the
    /// browser `/model` menu stay empty even though the route serves turns.
    #[test]
    fn the_production_catalog_answers_the_declared_models() {
        let dependencies =
            super::production_dependencies(super::tests::dead_host(), &RowConfig::default())
                .expect("dependencies");
        let discover = dependencies
            .discover_models
            .as_ref()
            .expect("the production catalog is wired");
        let models = discover(super::PROVIDER_KEY);
        assert_eq!(models.len(), crate::models::default_models().len());
        assert_eq!(models[0].provider, super::PROVIDER_KEY);
        assert_eq!(models[0].id, "deepseek-flash");
        assert_eq!(models[0].name, "DeepSeek-V4.1-Flash");
        assert!(
            models.iter().any(|model| model.id == "deepseek-v4-pro"),
            "the second default catalog entry rides too: {models:?}"
        );
    }

    #[test]
    fn an_absent_row_key_keeps_the_environment_defaults() {
        let row = RowConfig::parse(b"{}").expect("empty row");
        assert_eq!(row, RowConfig::default());
        assert_eq!(row.api_key_env, crate::auth::DEFAULT_API_KEY_ENV);
        assert_eq!(row.base_url, None);
        assert!(
            RowConfig::parse(br#"{"base-url":7}"#).is_err(),
            "a non-string base URL refuses"
        );
        assert!(
            RowConfig::parse(br#"{"api-key-env":""}"#).is_err(),
            "an empty credential name refuses"
        );
    }
}

// Rust guideline compliant 2026-10-26
