//! The C-ABI dylib plugin shell (PRD 4.5): the `fr-llm-anthropic` artifact
//! surface over the dougong dynamic channel.
//!
//! Kernel-family edge: this module is the only `dougong-abi` dependency in
//! the crate; the rest stays a plain rlib housing the provider behavior
//! (compat resolution, model materialization, later the two wire protocol
//! implementations and the adapter).
//!
//! The shell injects the `llm` service (PRD :336 `inject llm`), mirroring
//! dsh `llm-pi-ai` (`index.ts:94-95`: `inject = ['llm']`). The registration
//! protocol over the dynamic channel is refined by the runtime-registry
//! slice; this M1 shell carries the descriptor, the B2 generation trio (Q84-B2, Q85-C: the same fr-llm
//! helper hooked per provider shell), and the adapter-registration seam
//! the runtime-registry slice owns.

use std::collections::BTreeMap;
use std::sync::Arc;

use dougong_abi::{
    ABI_VERSION, HostExports, PluginExports, STATUS_CAPACITY, STATUS_FAILED, STATUS_OK, write_out,
};

/// The injected service name this shell consumes (PRD :336 `inject llm`).
pub const INJECTED_SERVICE: &str = "llm";

/// The dylib artifact's plugin name.
pub const PLUGIN_NAME: &str = "fr-llm-anthropic";

/// The generation-face service this shell provides (the runtime-registry
/// route target).
pub const FACE_SERVICE: &str = fr_wire::services::llm_anthropic::SERVICE_NAME;

/// The provider key the default route registers under.
pub const PROVIDER_KEY: &str = fr_wire::services::llm_anthropic::PROVIDER_KEY;

/// Method selector: shell metadata echo (`{}`).
pub const METHOD_DESCRIBE: u32 = 1;

pub use fr_llm::generation::{
    METHOD_ABORT, METHOD_BEGIN, METHOD_DRAIN, METHOD_IMAGE_REQUEST_PRICING, METHOD_LIST_MODELS,
    METHOD_LIST_PROVIDERS, METHOD_PREPARE_CALL, METHOD_RELEASE, METHOD_RESOLVE_MODEL_INFO,
};

/// The descriptor the loader consumes: the `llm-anthropic` generation
/// face provided, the `llm` service injected over the dynamic channel
/// plus the two providers the access resolver reads, no listeners in this
/// slice. The version is sourced from crate metadata so it cannot drift
/// from the artifact.
const DESCRIPTOR: &[u8] = concat!(
    "{\"name\":\"fr-llm-anthropic\",\"version\":\"",
    env!("CARGO_PKG_VERSION"),
    "\",\"provide\":[\"llm-anthropic\"],\"inject\":[\"llm\",\"attachments\",\"fs\"],\"listen\":{}}"
)
.as_bytes();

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
        fr_wire::services::llm::METHOD_DISCOVER_MODELS => {
            let mut request: serde_json::Value = serde_json::from_slice(payload)
                .map_err(|error| ShellFailure::Text(format!("discovery decode failed: {error}")))?;
            if request
                .get("apiKey")
                .and_then(serde_json::Value::as_str)
                .is_none()
                && let Some(host) = state.host
                && let Some(reference) =
                    request.get("apiKeyEnv").and_then(serde_json::Value::as_str)
            {
                let link = AccessLink { host };
                if let Some(key) = fr_credentials::resolve_credential(
                    |service, method, payload| link.require(service, method, payload),
                    reference,
                ) {
                    request["apiKey"] = serde_json::Value::String(key);
                }
            }
            match fr_llm::discovery::discover_listing(&request, &fr_net::http::UreqFetch::new()) {
                Ok(models) => serde_json::to_vec(&models)
                    .map_err(|error| ShellFailure::Text(error.to_string())),
                Err(error) => {
                    let body =
                        serde_json::to_vec(&serde_json::json!({"llmError": error.failure()}))
                            .map_err(|e| ShellFailure::Text(e.to_string()))?;
                    Err(ShellFailure::Llm(body))
                }
            }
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
        _ => Err(ShellFailure::Text(format!(
            "unknown fr-llm-anthropic method {method}"
        ))),
    }
}

/// The shell state: the generation service plus the copied emit vtable
/// its notification seam publishes `llm/chunk-ready` through.
pub struct ShellState {
    service: fr_llm::generation::GenerationService,
    host: Option<HostExports>,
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
            host: None,
        }
    }

    /// The hosted service (tests register the crate's adapter and drive
    /// the trio; production registration is the runtime-registry slice).
    #[must_use]
    pub const fn service(&self) -> &fr_llm::generation::GenerationService {
        &self.service
    }

    /// Parses the plugin's `providers` config and registers the
    /// production adapter, one route per hand-declared provider key.
    /// Empty config keeps the plugin dormant (no route, no grant).
    fn register_production_adapter(
        &self,
        host: HostExports,
        config: &[u8],
    ) -> Result<bool, String> {
        let profiles = production_profiles(config)?;
        let ns = "llm-anthropic";
        let discovery =
            serde_json::json!({"providers": [], "discoveryNamespaces": {ns: FACE_SERVICE}});
        let discovery_bytes = serde_json::to_vec(&discovery)
            .map_err(|error| format!("discovery namespace encode failed: {error}"))?;
        let link = AccessLink { host };
        link.require(
            INJECTED_SERVICE,
            fr_wire::services::llm::METHOD_REGISTER_DIRECTORY,
            &discovery_bytes,
        )?;
        link.grant(INJECTED_SERVICE, FACE_SERVICE)?;
        if profiles.is_empty() {
            return Ok(false);
        }
        let profiles = Arc::new(profiles);
        let profiles_view = Arc::clone(&profiles);
        let (remote_world, backend_error) =
            fr_llm::world_path::fetch_remote_world_fail_closed(|service, method, payload| {
                link.require(service, method, payload)
            });
        if let Some(error) = backend_error {
            eprintln!(
                "fr-llm-anthropic: {error}; treating the execution world as remote (no-path)"
            );
        }
        let options = crate::adapter::AnthropicAdapterOptions {
            profiles: Arc::new(move || (*profiles_view).clone()),
            resolve_api_key: Arc::new({
                // The 36f resolution chain: the managed store first, the
                // ambient launch environment as the fallback arm.
                let auth_link = AccessLink { host };
                move |provider, profile| {
                    crate::adapter::resolve_env_api_key(
                        &|name| {
                            fr_credentials::resolve_credential(
                                |service, method, payload| {
                                    auth_link.require(service, method, payload)
                                },
                                name,
                            )
                            .or_else(|| fr_config::process::var(name).ok())
                        },
                        provider,
                        profile,
                    )
                }
            }),
            fetch: Arc::new(fr_net::http::UreqFetch::new()),
            attachments: Some(wire_attachment_read(host)),
            image_access: Some(wire_image_access(host, remote_world)),
            file_read_path: Some(wire_file_read_path(host, remote_world)),
            now_ms: Arc::new(|| {
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |elapsed| {
                        u64::try_from(elapsed.as_millis()).unwrap_or(u64::MAX)
                    })
            }),
        };
        let adapter = Arc::new(crate::adapter::AnthropicAdapter::new(options));
        for provider in profiles.keys() {
            self.service.register_source(
                provider,
                Arc::new(fr_llm::generation::AdapterSource::new(Arc::clone(&adapter))),
            );
        }
        for provider in profiles.keys() {
            require_route(&link, provider)?;
        }
        let (directory, _discoveries) = crate::directory::directory_projection(&profiles, ns);
        let payload = serde_json::to_vec(&serde_json::json!({
            "providers": directory,
            "discoveryNamespaces": { ns: FACE_SERVICE }
        }))
        .map_err(|error| format!("directory encode failed: {error}"))?;
        link.require(
            INJECTED_SERVICE,
            fr_wire::services::llm::METHOD_REGISTER_DIRECTORY,
            &payload,
        )?;
        Ok(true)
    }
}

/// One copied host vtable with the synchronous require/grant the
/// production registration and the access resolver need (callable from
/// any adapter thread until `teardown` returns).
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

/// Builds the wire-backed execution-world access resolver (the dsh
/// adapter `imageAccess` closure: `resolveAttachments` + the runtime's
/// `resolveImageAccess`).
#[must_use]
pub fn wire_image_access(
    host: HostExports,
    remote_world: bool,
) -> crate::adapter::ImageAccessCallback {
    let link = AccessLink { host };
    Arc::new(move |reference: &fr_wire::ImageAttachmentRef| {
        if remote_world {
            return None;
        }
        let host_path = link.image_host_path(reference)?;
        let readonly_path = fr_llm::world_path::process_path_from_host_path(false, &host_path)?;
        Some(fr_llm::projection::ImageAttachmentAccess { readonly_path })
    })
}

/// Builds the wire-backed durable file path resolver (the dsh
/// `fileReadPath` closure: attachments `fileHostPath` + the fs face's
/// `processPathFromHostPath`).
///
/// Every failure answers `None` — the dsh closure's `undefined` — so the
/// file-consumption projection keeps the no-path handle arm and the
/// request never fails on resolution.
#[must_use]
pub fn wire_file_read_path(
    host: HostExports,
    remote_world: bool,
) -> crate::adapter::FileReadPathCallback {
    let link = AccessLink { host };
    Arc::new(move |reference: &fr_wire::FileAttachmentRef| {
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

/// Announces one provider route to the `llm` runtime (the
/// runtime-registry registration; the caller runs inside `setup`, where
/// the injected `llm` service is committed by the activation gating).
///
/// # Errors
///
/// The require failure text (a refused route fails the activation loudly
/// instead of booting a face the runtime cannot find).
fn require_route(link: &AccessLink, provider: &str) -> Result<(), String> {
    let payload = serde_json::json!({
        "provider": provider,
        "service": FACE_SERVICE,
    });
    let bytes = serde_json::to_vec(&payload)
        .map_err(|error| format!("fr-llm-anthropic: route encode failed: {error}"))?;
    link.require(
        INJECTED_SERVICE,
        fr_wire::services::llm::METHOD_REGISTER_ROUTE,
        &bytes,
    )?;
    Ok(())
}

/// Parses the plugin config into the hand-declared route profiles. An
/// absent/empty `providers` object yields an empty map (dormant plugin).
fn production_profiles(
    config: &[u8],
) -> Result<BTreeMap<String, crate::config::ResolvedRouteProfile>, String> {
    let value: serde_json::Value = if config.is_empty() {
        serde_json::json!({})
    } else {
        serde_json::from_slice(config)
            .map_err(|error| format!("fr-llm-anthropic: config must be JSON: {error}"))?
    };
    let Some(providers) = value.get("providers") else {
        return Ok(BTreeMap::new());
    };
    let providers = providers
        .as_object()
        .ok_or_else(|| "fr-llm-anthropic: providers must be an object".to_owned())?;
    let mut profiles = BTreeMap::new();
    for (provider, raw) in providers {
        profiles.insert(
            provider.clone(),
            crate::config::resolve_route_profile(provider, raw)?,
        );
    }
    Ok(profiles)
}

impl std::fmt::Debug for ShellState {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ShellState")
            .field("service", &self.service)
            .field("host", &self.host.is_some())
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
    let emit = if host.is_null() {
        None
    } else {
        // SAFETY: the vtable contract guarantees validity for this call;
        // copying by value is the sanctioned pattern (dylib-plugin.md).
        Some(fr_llm::generation::EmitVtable::new(unsafe { *host }))
    };
    let mut state = ShellState::new(emit);
    if !host.is_null() {
        // SAFETY: the setup contract supplies a valid vtable copy.
        state.host = Some(unsafe { *host });
    }
    if host.is_null() {
        // No host: no runtime to register into (the unit-test shell).
        return Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>();
    }
    // SAFETY: non-null by the arm above; the copy is the sanctioned pattern.
    let copied = unsafe { *host };
    let config: &[u8] = if config_len == 0 || config.is_null() {
        &[]
    } else {
        // SAFETY: the host contract delivers `config_len` readable bytes.
        unsafe { fr_host_link::read_host_slice(config, config_len) }
    };
    let config_value: serde_json::Value = if config.is_empty() {
        serde_json::Value::Null
    } else {
        match serde_json::from_slice(config) {
            Ok(value) => value,
            Err(error) => {
                report_setup_failure(&error.to_string());
                return std::ptr::null_mut();
            }
        }
    };
    if let Err(error) = fr_schema::validate_plugin_config("fr-llm-anthropic", &config_value) {
        report_setup_failure(&error);
        return std::ptr::null_mut();
    }
    if let Err(error) = state.register_production_adapter(copied, config) {
        report_setup_failure(&error);
        return std::ptr::null_mut();
    }
    Box::into_raw(Box::new(state)).cast::<std::ffi::c_void>()
}

/// Prints one single-line activation failure (the stderr face; the boot
/// diagnostics surface it in the loader's activation report).
fn report_setup_failure(error: &str) {
    eprintln!("fr-llm-anthropic: activation failed: {error}");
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

/// Export table for the fr-llm-anthropic dylib artifact; the host resolves
/// this symbol by name at load time.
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
    use super::{METHOD_BEGIN, METHOD_DESCRIBE, PLUGIN_NAME, ShellState, dispatch};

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
            super::ShellFailure::Text(ref text) if text.contains("unknown fr-llm-anthropic method 9")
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
        assert_eq!(parsed["provide"], serde_json::json!(["llm-anthropic"]));
        assert_eq!(
            parsed["inject"],
            serde_json::json!(["llm", "attachments", "fs"])
        );
        assert_eq!(parsed["listen"], serde_json::json!({}));
    }

    #[test]
    fn production_profiles_parse_the_providers_object() {
        let config = br#"{"providers":{"anthropic":{"api":"anthropic-messages","base-url":"http://127.0.0.1:1/v1","models":[{"id":"mock-model"}]}}}"#;
        let profiles = super::production_profiles(config).expect("profiles");
        assert!(profiles.contains_key("anthropic"));
    }

    #[test]
    fn empty_provider_config_keeps_the_plugin_dormant() {
        let profiles = super::production_profiles(br#"{"providers":{}}"#).expect("empty");
        assert!(profiles.is_empty());
    }

    /// The production setup registers the hand-declared route and the
    /// grant; a prepared call then reaches the adapter without a network
    /// attempt (the route exists).
    #[expect(
        clippy::too_many_lines,
        reason = "the fake host mirrors the full HostExports surface; splitting it would scatter the ABI fixture"
    )]
    #[test]
    fn anthropic_shell_registers_the_production_route() {
        use dougong_abi::{HostExports, STATUS_OK, write_out};

        struct Host {
            routes: std::sync::Mutex<Vec<(String, String)>>,
            grants: std::sync::Mutex<Vec<(String, String)>>,
        }

        unsafe extern "C" fn host_require(
            handle: *mut std::ffi::c_void,
            service: *const u8,
            service_len: usize,
            method: u32,
            in_data: *const u8,
            in_len: usize,
            out: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            // SAFETY: the test host passes its own `Host` pointer.
            let host = unsafe { &*(handle.cast::<Host>()) };
            // SAFETY: the host contract supplies the declared bytes.
            let service = unsafe { fr_host_link::read_host_slice(service, service_len) };
            let service = String::from_utf8_lossy(service);
            if service == fr_wire::services::llm::SERVICE_NAME
                && method == fr_wire::services::llm::METHOD_REGISTER_DIRECTORY
            {
                let body = b"{}";
                // SAFETY: the host contract supplies the out buffer.
                if unsafe { write_out(body, out, cap, out_len) } {
                    return STATUS_OK;
                }
                return dougong_abi::STATUS_CAPACITY;
            }
            if service == fr_wire::services::llm::SERVICE_NAME
                && method == fr_wire::services::llm::METHOD_FS_BACKEND
            {
                let body = br#"{"backend":"local"}"#;
                // SAFETY: the host contract supplies the out buffer.
                if unsafe { write_out(body, out, cap, out_len) } {
                    return STATUS_OK;
                }
                return dougong_abi::STATUS_CAPACITY;
            }
            if service == fr_wire::services::llm::SERVICE_NAME {
                // SAFETY: the host contract supplies `in_len` readable bytes.
                let payload: serde_json::Value = serde_json::from_slice(unsafe {
                    fr_host_link::read_host_slice(in_data, in_len)
                })
                .unwrap_or_default();
                let provider = payload["provider"].as_str().unwrap_or_default();
                let route_service = payload["service"].as_str().unwrap_or_default();
                host.routes
                    .lock()
                    .expect("routes")
                    .push((provider.to_owned(), route_service.to_owned()));
                let body = b"{}";
                // SAFETY: the host contract supplies the out buffer.
                if unsafe { write_out(body, out, cap, out_len) } {
                    return STATUS_OK;
                }
                return dougong_abi::STATUS_CAPACITY;
            }
            host.routes
                .lock()
                .expect("routes")
                .push((service.into_owned(), "unexpected".to_owned()));
            dougong_abi::STATUS_FAILED
        }

        unsafe extern "C" fn host_grant(
            handle: *mut std::ffi::c_void,
            target: *const u8,
            target_len: usize,
            granted: *const u8,
            granted_len: usize,
        ) -> i32 {
            // SAFETY: the test host passes its own `Host` pointer.
            let host = unsafe { &*(handle.cast::<Host>()) };
            // SAFETY: the host contract supplies the declared bytes.
            let target = unsafe { fr_host_link::read_host_slice(target, target_len) };
            // SAFETY: same contract.
            let granted = unsafe { fr_host_link::read_host_slice(granted, granted_len) };
            host.grants.lock().expect("grants").push((
                String::from_utf8_lossy(target).into_owned(),
                String::from_utf8_lossy(granted).into_owned(),
            ));
            STATUS_OK
        }

        unsafe extern "C" fn quiet_emit(
            _handle: *mut std::ffi::c_void,
            _event: *const u8,
            _event_len: usize,
            _payload: *const u8,
            _payload_len: usize,
        ) -> i32 {
            STATUS_OK
        }

        unsafe extern "C" fn quiet_dispatch(
            _handle: *mut std::ffi::c_void,
            _event: *const u8,
            _event_len: usize,
            _mode: u32,
            _payload: *const u8,
            _payload_len: usize,
            _out: *mut u8,
            _cap: usize,
            _out_len: *mut usize,
        ) -> i32 {
            STATUS_OK
        }

        let host = Box::leak(Box::new(Host {
            routes: std::sync::Mutex::new(Vec::new()),
            grants: std::sync::Mutex::new(Vec::new()),
        }));
        let exports = HostExports {
            host_handle: std::ptr::from_ref(host)
                .cast::<std::ffi::c_void>()
                .cast_mut(),
            require: host_require,
            grant: host_grant,
            emit: quiet_emit,
            dispatch: quiet_dispatch,
            realm_spawn: fr_wire::vtable::realm_stubs::spawn,
            realm_retire: fr_wire::vtable::realm_stubs::retire,
            realm_require: fr_wire::vtable::realm_stubs::require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let state = ShellState::new(None);
        let config = br#"{"providers":{"anthropic":{"api":"anthropic-messages","base-url":"http://127.0.0.1:1/v1","models":[{"id":"mock-model"}]}}}"#;
        assert!(
            state
                .register_production_adapter(exports, config)
                .expect("register")
        );
        assert_eq!(
            host.routes.lock().expect("routes").as_slice(),
            [("anthropic".to_owned(), "llm-anthropic".to_owned())]
        );
        assert_eq!(
            host.grants.lock().expect("grants").as_slice(),
            [("llm".to_owned(), "llm-anthropic".to_owned())]
        );
        let prepared = br#"{"config":{"provider":"anthropic","model":"mock-model"}}"#;
        dispatch(&state, super::METHOD_PREPARE_CALL, prepared).expect("prepared call");
    }

    /// The wire-backed attachment read seam (dsh
    /// `ctx.get('attachments')`): the request carries the durable
    /// reference plus the route target, and the reply rebuilds the shared
    /// request-image shape without any provider-side normalization.
    #[test]
    fn wire_attachment_read_projects_the_route_target() {
        use dougong_abi::{HostExports, STATUS_OK, write_out};

        struct AttachmentHost {
            reply: Vec<u8>,
        }

        unsafe extern "C" fn attachment_require(
            host: *mut std::ffi::c_void,
            _service: *const u8,
            _service_len: usize,
            method: u32,
            _in_data: *const u8,
            _in_len: usize,
            out: *mut u8,
            cap: usize,
            out_len: *mut usize,
        ) -> i32 {
            if method != fr_wire::services::attachments::METHOD_READ_IMAGE_REQUEST {
                return dougong_abi::STATUS_FAILED;
            }
            // SAFETY: the test host passes its own `AttachmentHost` pointer.
            let host = unsafe { &*host.cast::<AttachmentHost>() };
            // SAFETY: the host contract supplies the out buffer.
            if unsafe { write_out(&host.reply, out, cap, out_len) } {
                STATUS_OK
            } else {
                dougong_abi::STATUS_CAPACITY
            }
        }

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
        let host = Box::leak(Box::new(AttachmentHost {
            reply: body.into_bytes(),
        }));
        let exports = HostExports {
            host_handle: std::ptr::from_ref(host)
                .cast::<std::ffi::c_void>()
                .cast_mut(),
            require: attachment_require,
            ..fr_wire::vtable::inert_host_exports()
        };
        let read = super::wire_attachment_read(exports);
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
}

// Rust guideline compliant 2026-10-26
