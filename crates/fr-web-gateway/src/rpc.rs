// Rust guideline compliant 2026-11-23
//! The `/api` unary RPC seat (REQ-FR-WEB-RPC; appendix v3 §8.6; dsh
//! `client/connection/src/rpc-host.ts` `rpcFetchHandler` +
//! `api/gateway/src/index.ts` `dispatchRpc`/`prepareInvocation`).
//!
//! One `/api` request that no exact route claims reaches this seat. The order is
//! fixed: endpoint shape → media type → JSON body → exact envelope → descriptor
//! resolution → exact named args → `fr-schema` validation → access decide →
//! aggregate dispatch. A refused step never reaches the adapter, and the
//! adapter never re-enters the gateway (one direction per request).
//!
//! The wire documents (`ServerResponse`, the projection, `parse_endpoint`) live
//! in [`fr_wire::web_rpc`] so the adapter links the same definition.

use serde_json::Value;

use fr_wire::web::{RouteReply, RouteRequest};
use fr_wire::web_rpc::{self, JsonRequest, RpcError, RpcResult};

use crate::access::{AccessOutcome, Decider, decide_call};
use crate::resource_reader::ReaderRef;
use crate::schema_gate::{EndpointDescriptor, GateFailure, Mode, validate_arguments};
use fr_wire::access::{Principal, ResourceResolution, ResourceSource};

/// The `/api` prefix seat the gateway registers on the carrier.
pub const API_PREFIX: &str = "/api";

/// The mux WebSocket upgrade path (appendix v3 §11).
///
/// The browser's transport constant `REMOTE_STREAM_MUX_PATH`. The listener
/// serves an upgrade only through its UPGRADE table, so this exact path must
/// be registered as an upgrade route; the `/api` prefix seat does not serve a
/// 101.
pub const MUX_UPGRADE_PATH: &str = "/api/remote.mux";

/// The endpoint-segment charset (verbatim dsh `ENDPOINT_SEGMENT_PATTERN`): a
/// segment outside this set makes the whole path 404.
const ENDPOINT_SEGMENT_ALLOWED: fn(char) -> bool =
    |ch: char| ch.is_ascii_alphanumeric() || matches!(ch, '_' | '$' | '.' | '-');

/// The aggregate dispatch face the seat calls after access passes.
pub trait RpcCaller: Send + Sync {
    /// Calls one endpoint with its validated named arguments.
    ///
    /// # Errors
    ///
    /// An unreachable adapter (`gateway/service-unavailable`) or an unparseable
    /// reply (`gateway/internal`).
    fn call(
        &self,
        endpoint: &str,
        args: &Value,
        principal: &Principal,
        rpc_id: &str,
    ) -> Result<RpcResult, RpcError>;
}

/// The resource-reader face the seat consults for a descriptor's `resources`.
pub trait ResourceReader: Send + Sync {
    /// Reads one reader endpoint's ids.
    ///
    /// # Errors
    ///
    /// A reader failure makes the resources invalid (refused before any policy).
    fn read(&self, reader: &ReaderRef, args: &[Value]) -> Result<ResourceSource, String>;
}

/// The descriptor registry a seat resolves against (the W1-c
/// `register-endpoint` face populates it).
pub type DescriptorLookup<'a> = &'a dyn Fn(&str, &str) -> Option<EndpointDescriptor>;

/// Everything one `/api` request needs to reach the dispatch bridge.
pub struct Seat<'a> {
    /// The descriptor registry (returns the endpoint's descriptor, or `None`).
    pub descriptors: DescriptorLookup<'a>,
    /// The access decision face (the `remoteAccess` service).
    pub decider: &'a dyn Decider,
    /// The aggregate adapter.
    pub caller: &'a dyn RpcCaller,
    /// The resource reader (consulted only when a descriptor declares one).
    pub reader: &'a dyn ResourceReader,
    /// The seat-special `$events/result` handler (dsh `claimsEndpoint` claims it
    /// before any descriptor; the gateway answers it over the admitted peer). A
    /// seat that serves no forwarded events leaves it `None` (the endpoint then
    /// 404s like any unclaimed path).
    pub event_result: Option<&'a dyn Fn(&RouteRequest) -> SeatOutcome>,
}

impl std::fmt::Debug for Seat<'_> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Seat").finish_non_exhaustive()
    }
}

/// One `/api` request's outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SeatOutcome {
    /// Answer with this reply (the envelope or a media-type error).
    Reply(RouteReply),
}

/// Serves one `/api` request on the RPC seat.
///
/// The `request` is the carrier's already-admitted document: its `peer` field
/// is the one identity source (a missing peer is `gateway/peer-disposed`).
///
/// The order is fixed (appendix v3 §6.3): endpoint shape → media type → JSON
/// body → exact envelope → payload shape → admitted Peer → descriptor
/// resolution → mode check → exact named args → access decide → dispatch.
#[must_use]
pub fn serve(seat: &Seat<'_>, request: &RouteRequest) -> SeatOutcome {
    let Some(endpoint) = request_endpoint(request) else {
        return not_found();
    };
    if !request.method.eq_ignore_ascii_case("POST") {
        return not_found();
    }
    if !has_json_media_type(request) {
        return SeatOutcome::Reply(text_reply(415, "content type must be application/json"));
    }
    // `$events/result` is claimed before any descriptor (it has none): the seat
    // answers it over the admitted peer (dsh `claimsEndpoint`).
    if endpoint == crate::frames::EVENT_RESULT_ENDPOINT {
        return seat
            .event_result
            .map_or_else(not_found, |handler| handler(request));
    }
    let Ok(body) = decode_body(request) else {
        return SeatOutcome::Reply(text_reply(400, "body is not JSON"));
    };
    let envelope = match JsonRequest::parse(&body) {
        Ok(envelope) => envelope,
        Err(issues) => {
            let rpc_id = web_rpc::rpc_id_of(&body);
            return envelope_reply(rpc_id.as_deref(), bad_request_issues(issues));
        }
    };
    if envelope.method != endpoint {
        return envelope_reply(
            Some(&envelope.rpc_id),
            RpcResult::failure(RpcError::plain(
                web_rpc::CODE_BAD_REQUEST,
                format!(
                    "method {} does not match endpoint {}",
                    quote(&envelope.method),
                    quote(&endpoint)
                ),
            )),
        );
    }
    let args = match envelope.args() {
        Ok(args) => args,
        Err(message) => {
            return envelope_reply(
                Some(&envelope.rpc_id),
                RpcResult::failure(RpcError::at_endpoint(
                    web_rpc::CODE_INTERNAL,
                    &endpoint,
                    message,
                )),
            );
        }
    };
    let principal = match admitted_principal(request) {
        Ok(principal) => principal,
        Err(error) => return envelope_reply(Some(&envelope.rpc_id), RpcResult::failure(error)),
    };
    dispatch(seat, &endpoint, &principal, &envelope.rpc_id, &args)
}

/// Decodes one `/api` request body into its JSON value and unwraps the envelope.
///
/// The `$events/result` seat-special reads the result document from the `args`
/// payload. A missing media type, an undecodable body, or a malformed envelope
/// answers the matching refusal.
///
/// # Errors
///
/// The refusal [`SeatOutcome`] the caller returns verbatim.
pub fn decode_args_for_special(request: &RouteRequest) -> Result<Value, SeatOutcome> {
    if !has_json_media_type(request) {
        return Err(SeatOutcome::Reply(text_reply(
            415,
            "content type must be application/json",
        )));
    }
    let Ok(body) = decode_body(request) else {
        return Err(SeatOutcome::Reply(text_reply(400, "body is not JSON")));
    };
    let Ok(envelope) = JsonRequest::parse(&body) else {
        return Err(envelope_reply(
            web_rpc::rpc_id_of(&body).as_deref(),
            RpcResult::failure(RpcError::plain(
                web_rpc::CODE_BAD_REQUEST,
                "the request envelope is malformed",
            )),
        ));
    };
    envelope.args().map_err(|_error| {
        envelope_reply(
            Some(&envelope.rpc_id),
            RpcResult::failure(RpcError::plain(
                web_rpc::CODE_BAD_REQUEST,
                "the request envelope is malformed",
            )),
        )
    })
}

/// Builds one void `{ok:true}` success reply for a seat-special endpoint (the
/// `$events/result` seat answers the standard server-response projection with an
/// absent value; dsh `{ok:true, value:undefined}`).
#[must_use]
pub fn void_success() -> SeatOutcome {
    envelope_reply(Some(web_rpc::INVALID_REQUEST_RPC_ID), RpcResult::void())
}

/// Builds one plain failure reply for a seat-special endpoint (no rpc envelope to
/// echo, so the projected server-response carries a synthetic id).
#[must_use]
pub fn plain_failure(code: &str, message: &str) -> SeatOutcome {
    envelope_reply(
        Some(web_rpc::INVALID_REQUEST_RPC_ID),
        RpcResult::failure(RpcError::plain(code, message)),
    )
}

/// The endpoint a request's path names (the `namespace/method` split).
fn request_endpoint(request: &RouteRequest) -> Option<String> {
    endpoint_from_path(&request.path)
}

/// Whether a request carries the one accepted media type.
fn has_json_media_type(request: &RouteRequest) -> bool {
    request
        .header("content-type")
        .and_then(|value| value.split(';').next())
        .map(str::trim)
        .map(str::to_ascii_lowercase)
        .as_deref()
        == Some(web_rpc::JSON_MEDIA_TYPE)
}

/// Steps 5–8 once the envelope and arguments are parsed: descriptor resolution,
/// the mode check, exact named args, access decide, then the aggregate dispatch.
fn dispatch(
    seat: &Seat<'_>,
    endpoint: &str,
    principal: &Principal,
    rpc_id: &str,
    args: &Value,
) -> SeatOutcome {
    let (namespace, method) = web_rpc::parse_endpoint(endpoint).unwrap_or_default();
    let Some(descriptor) = (seat.descriptors)(namespace, method) else {
        return envelope_reply(
            Some(rpc_id),
            RpcResult::failure(RpcError::at_endpoint(
                web_rpc::CODE_INVOCATION_UNAVAILABLE,
                endpoint,
                "no active endpoint exports this method",
            )),
        );
    };
    if descriptor.mode != Mode::Unary {
        return envelope_reply(
            Some(rpc_id),
            RpcResult::failure(RpcError::at_endpoint(
                web_rpc::CODE_SIGNATURE_INVALID,
                endpoint,
                "stream methods must be opened through the stream carrier",
            )),
        );
    }
    let validated = match validate_arguments(&descriptor, args) {
        Ok(validated) => validated,
        Err(failure) => return envelope_reply(Some(rpc_id), gate_failure(endpoint, &failure)),
    };
    let args = Value::Object(validated.args);
    if let Some(refusal) = decide_access(seat, endpoint, principal, &descriptor, &args) {
        return envelope_reply(Some(rpc_id), RpcResult::failure(refusal));
    }
    match seat.caller.call(endpoint, &args, principal, rpc_id) {
        Ok(result) => envelope_reply(Some(rpc_id), result),
        Err(error) => envelope_reply(Some(rpc_id), RpcResult::failure(error)),
    }
}

/// One stream-open refusal as the stream's error frame needs it (a code, message,
/// and details, decoupled from the richer [`RpcError`] so the stream path need not
/// borrow the whole wire error document).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Refusal {
    /// The stable failure code.
    pub code: String,
    /// The correction-oriented message.
    pub message: String,
    /// The structured details.
    pub details: Value,
}

impl From<RpcError> for Refusal {
    fn from(error: RpcError) -> Self {
        Self {
            code: error.code,
            message: error.message,
            details: error.details,
        }
    }
}

/// The result of preparing a stream open: the validated arguments (the adapter's
/// input) or the refusal the gateway reports on that stream.
#[derive(Debug)]
pub enum StreamPrepare {
    /// The stream may open with these arguments.
    Ready(Value),
    /// The open is refused (the error rides the stream's error frame).
    Refused(RpcError),
}

/// Prepares one stream open through the same fixed order the unary seat runs.
///
/// Descriptor resolution and the mode check, exact named args + `fr-schema`, then
/// the access decision (appendix v3 §6.3), so a stream open cannot bypass a step
/// the unary call would enforce.
///
/// # Errors
///
/// Never; a refusal is [`StreamPrepare::Refused`].
#[must_use]
pub fn prepare_stream_open(
    seat: &Seat<'_>,
    endpoint: &str,
    principal: &Principal,
    args: &Value,
) -> StreamPrepare {
    let (namespace, method) = web_rpc::parse_endpoint(endpoint).unwrap_or_default();
    let Some(descriptor) = (seat.descriptors)(namespace, method) else {
        return StreamPrepare::Refused(RpcError::at_endpoint(
            web_rpc::CODE_INVOCATION_UNAVAILABLE,
            endpoint,
            "no active endpoint exports this method",
        ));
    };
    if descriptor.mode != Mode::Stream {
        return StreamPrepare::Refused(RpcError::at_endpoint(
            web_rpc::CODE_SIGNATURE_INVALID,
            endpoint,
            "this endpoint is not a stream method",
        ));
    }
    let validated = match validate_arguments(&descriptor, args) {
        Ok(validated) => validated,
        Err(failure) => return StreamPrepare::Refused(gate_error(endpoint, &failure)),
    };
    let args = Value::Object(validated.args);
    if let Some(refusal) = decide_access(seat, endpoint, principal, &descriptor, &args) {
        return StreamPrepare::Refused(refusal);
    }
    StreamPrepare::Ready(args)
}

/// Errors returned by [`prepare_stream_open`] as a result (a thin wrapper so the
/// stream path can `?`).
impl StreamPrepare {
    /// The validated arguments, or the refusal for the stream's error frame.
    ///
    /// # Errors
    ///
    /// The refusal.
    pub fn into_ready(self) -> Result<Value, Refusal> {
        match self {
            Self::Ready(args) => Ok(args),
            Self::Refused(error) => Err(error.into()),
        }
    }
}

/// Step 7: the access decision point, answering the refusal error when the call
/// must not proceed (a refusal never reaches the adapter).
fn decide_access(
    seat: &Seat<'_>,
    endpoint: &str,
    principal: &Principal,
    descriptor: &EndpointDescriptor,
    args: &Value,
) -> Option<RpcError> {
    let resources = descriptor.resources.as_ref().map_or_else(
        || ResourceResolution::Resolved(vec![fr_wire::access::Resource::global()]),
        |reader| read_resources(seat.reader, reader, args),
    );
    match decide_call(seat.decider, principal, descriptor, &resources, Some(args)) {
        AccessOutcome::Allow => None,
        AccessOutcome::Denied { action, reason } => Some(RpcError::new(
            web_rpc::CODE_REMOTE_ACCESS_DENIED,
            format!("remote access: {endpoint}: access denied ({reason})"),
            crate::access::denied_details(&action, &reason),
        )),
        AccessOutcome::ResourceInvalid => Some(RpcError::new(
            web_rpc::CODE_REMOTE_ACCESS_DENIED,
            format!("remote access: {endpoint}: access denied (resource-invalid)"),
            crate::access::denied_details(endpoint, crate::access::REASON_RESOURCE_INVALID),
        )),
    }
}

/// Reads the principal from the carrier's admitted Peer (the one identity
/// source; an absent or malformed Peer refuses fail-closed).
fn admitted_principal(request: &RouteRequest) -> Result<Principal, RpcError> {
    let Some(peer) = request.peer.as_ref() else {
        return Err(RpcError::plain(
            web_rpc::CODE_PEER_DISPOSED,
            "the request carries no admitted Peer",
        ));
    };
    principal_of(peer)
}

/// Reads one descriptor's declared resources through the reader face.
fn read_resources(
    reader: &dyn ResourceReader,
    reference: &ReaderRef,
    args: &Value,
) -> ResourceResolution {
    let positional: Vec<Value> = vec![args.clone()];
    let source = reader
        .read(reference, &positional)
        .unwrap_or(ResourceSource::Invalid);
    match source {
        ResourceSource::Ids(ids) if !ids.is_empty() => ResourceResolution::Resolved(
            ids.into_iter()
                .map(|id| fr_wire::access::Resource::scoped("session", &id))
                .collect(),
        ),
        _ => ResourceResolution::Invalid,
    }
}

/// Extracts the canonical endpoint from a `/api/<namespace>/<method>` path.
///
/// A segment outside the endpoint charset, an empty segment, a `.`/`..` segment,
/// or more than two segments makes the path no endpoint (the caller answers
/// 404).
#[must_use]
pub fn endpoint_from_path(path: &str) -> Option<String> {
    let rest = path.strip_prefix(API_PREFIX)?;
    let rest = rest.strip_prefix('/')?;
    if rest.is_empty() {
        return None;
    }
    let mut count = 0_usize;
    for segment in rest.split('/') {
        if segment.is_empty() || segment == "." || segment == ".." {
            return None;
        }
        if !segment.chars().all(ENDPOINT_SEGMENT_ALLOWED) {
            return None;
        }
        count += 1;
    }
    // The `claimsEndpoint` gate: an endpoint is exactly `<namespace>/<method>`;
    // a deeper path belongs to some other seat (dsh answers 404, not a failure).
    (count == 2).then(|| rest.to_owned())
}

/// Decodes the request body (base64) into JSON.
fn decode_body(request: &RouteRequest) -> Result<Value, ()> {
    let bytes = if request.body.is_empty() {
        Vec::new()
    } else {
        fr_wire::base64::decode_base64(&request.body).map_err(|_decode| ())?
    };
    serde_json::from_slice(&bytes).map_err(|_decode| ())
}

/// Reads the principal from the carrier's Peer document (`{id, principal,
/// interactions}`), refusing an unexpected shape.
fn principal_of(peer: &Value) -> Result<Principal, RpcError> {
    let Some(kind) = peer.get("principal").and_then(Value::as_str) else {
        return Err(RpcError::plain(
            web_rpc::CODE_PEER_DISPOSED,
            "the admitted Peer carries no principal",
        ));
    };
    if kind == "owner" {
        return Ok(Principal::owner());
    }
    let id = peer
        .get("id")
        .and_then(Value::as_str)
        .unwrap_or_default()
        .to_owned();
    Ok(Principal::other(kind, &id))
}

/// A 404 reply (non-POST or a malformed endpoint).
fn not_found() -> SeatOutcome {
    SeatOutcome::Reply(text_reply(404, "not found"))
}

/// A plain-text reply.
fn text_reply(status: u16, body: &str) -> RouteReply {
    let mut reply = RouteReply::status_only(status);
    reply.headers.push((
        "content-type".to_owned(),
        "text/plain; charset=utf-8".to_owned(),
    ));
    reply.body = fr_wire::base64::encode_base64(body.as_bytes());
    reply
}

/// A JSON-envelope reply (status 200) with the projected body.
fn envelope_reply(rpc_id: Option<&str>, result: RpcResult) -> SeatOutcome {
    let rpc_id = rpc_id.unwrap_or(web_rpc::INVALID_REQUEST_RPC_ID);
    match web_rpc::project_result(rpc_id, result) {
        Ok(projected) => {
            let mut reply = RouteReply::status_only(200);
            reply
                .headers
                .push(("content-type".to_owned(), projected.content_type));
            reply.body = fr_wire::base64::encode_base64(&projected.body);
            SeatOutcome::Reply(reply)
        }
        Err(_) => SeatOutcome::Reply(text_reply(500, "handler failure: attachment projection")),
    }
}

/// The `gateway/bad-request` result for one malformed envelope.
fn bad_request_issues(issues: Vec<web_rpc::EnvelopeIssue>) -> RpcResult {
    let issues: Vec<Value> = issues
        .into_iter()
        .map(|issue| serde_json::json!({ "path": issue.path, "message": issue.message }))
        .collect();
    RpcResult::failure(RpcError::new(
        web_rpc::CODE_BAD_REQUEST,
        "invalid client-request message",
        serde_json::json!({ "issues": issues }),
    ))
}

/// The `gateway/input-invalid` / `gateway/arguments-invalid` result for one
/// gate failure.
fn gate_failure(endpoint: &str, failure: &GateFailure) -> RpcResult {
    RpcResult::failure(gate_error(endpoint, failure))
}

/// One gate failure as the wire error (the stream path reports it on an error
/// frame; the unary path wraps it in a result envelope).
fn gate_error(endpoint: &str, failure: &GateFailure) -> RpcError {
    let mut details = serde_json::json!({ "endpoint": endpoint });
    if !failure.field.is_empty()
        && let Some(map) = details.as_object_mut()
    {
        map.insert("field".to_owned(), Value::String(failure.field.clone()));
    }
    RpcError::new(&failure.code, failure.message.clone(), details)
}

/// JSON-quotes one string with the wire's escaping.
fn quote(text: &str) -> String {
    serde_json::to_string(text).unwrap_or_else(|_| format!("\"{text}\""))
}

#[cfg(test)]
mod tests {
    use super::{Seat, SeatOutcome, endpoint_from_path, serve};
    use crate::access::Decider;
    use crate::resource_reader::ReaderRef;
    use crate::rpc::{ResourceReader, RpcCaller};
    use crate::schema_gate::{EndpointDescriptor, Mode, WireParameter, WireSchema};
    use fr_wire::access::{DecideRequest, PolicyDecision, Principal, Resource, ResourceSource};
    use fr_wire::web::RouteRequest;
    use fr_wire::web_rpc::{RpcError, RpcResult, endpoint_name};
    use serde_json::{Value, json};
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    // ---- fixtures -------------------------------------------------------

    fn list_descriptor() -> EndpointDescriptor {
        EndpointDescriptor {
            namespace: "session".to_owned(),
            method: "list".to_owned(),
            mode: Mode::Unary,
            parameters: vec![WireParameter {
                wire: "sessionId".to_owned(),
                required: true,
                schema: WireSchema::String {
                    candidates: Vec::new(),
                },
            }],
            resources: None,
            cancellation: false,
        }
    }

    /// A registry the seat resolves against (one `session/list` descriptor).
    #[derive(Default)]
    struct Registry(BTreeMap<String, EndpointDescriptor>);

    impl Registry {
        fn with(descriptors: impl IntoIterator<Item = EndpointDescriptor>) -> Self {
            let mut map = BTreeMap::new();
            for descriptor in descriptors {
                map.insert(
                    endpoint_name(&descriptor.namespace, &descriptor.method),
                    descriptor,
                );
            }
            Self(map)
        }
        fn list() -> Self {
            Self::with([list_descriptor()])
        }
        fn lookup(&self) -> crate::rpc::DescriptorLookup<'_> {
            let view: &BTreeMap<String, EndpointDescriptor> = &self.0;
            Box::leak(Box::new(move |namespace: &str, method: &str| {
                view.get(&endpoint_name(namespace, method)).cloned()
            }))
        }
    }

    /// A decider whose answer and call count the test controls.
    struct ScriptedDecider {
        answer: PolicyDecision,
        calls: Mutex<usize>,
    }

    impl ScriptedDecider {
        fn allow() -> Self {
            Self {
                answer: PolicyDecision::allow(),
                calls: Mutex::new(0),
            }
        }
        fn deny(reason: &str) -> Self {
            Self {
                answer: PolicyDecision::deny(reason),
                calls: Mutex::new(0),
            }
        }
        fn calls(&self) -> usize {
            *self.calls.lock().expect("lock")
        }
    }

    impl Decider for ScriptedDecider {
        fn decide(&self, _request: &DecideRequest) -> Result<PolicyDecision, String> {
            *self.calls.lock().expect("lock") += 1;
            Ok(self.answer.clone())
        }
    }

    /// A decider that always fails (the unreachable `remoteAccess` arm).
    struct FailingDecider(Mutex<usize>);

    impl Decider for FailingDecider {
        fn decide(&self, _request: &DecideRequest) -> Result<PolicyDecision, String> {
            *self.0.lock().expect("lock") += 1;
            Err("remoteAccess is unavailable".to_owned())
        }
    }

    /// A caller whose reply and call count the test controls.
    struct ScriptedCaller {
        reply: Box<dyn Fn() -> Result<RpcResult, RpcError> + Send + Sync>,
        calls: Mutex<usize>,
        last: Mutex<Option<(String, Value, Principal, String)>>,
    }

    impl ScriptedCaller {
        fn ok(value: Value) -> Self {
            Self {
                reply: Box::new(move || Ok(RpcResult::value(value.clone()))),
                calls: Mutex::new(0),
                last: Mutex::new(None),
            }
        }
        fn void() -> Self {
            Self {
                reply: Box::new(|| Ok(RpcResult::void())),
                calls: Mutex::new(0),
                last: Mutex::new(None),
            }
        }
        fn failing(error: RpcError) -> Self {
            Self {
                reply: Box::new(move || Err(error.clone())),
                calls: Mutex::new(0),
                last: Mutex::new(None),
            }
        }
        fn business(error: RpcError) -> Self {
            Self {
                reply: Box::new(move || Ok(RpcResult::failure(error.clone()))),
                calls: Mutex::new(0),
                last: Mutex::new(None),
            }
        }
        fn calls(&self) -> usize {
            *self.calls.lock().expect("lock")
        }
        fn last(&self) -> Option<(String, Value, Principal, String)> {
            self.last.lock().expect("lock").clone()
        }
    }

    impl RpcCaller for ScriptedCaller {
        fn call(
            &self,
            endpoint: &str,
            args: &Value,
            principal: &Principal,
            rpc_id: &str,
        ) -> Result<RpcResult, RpcError> {
            *self.calls.lock().expect("lock") += 1;
            *self.last.lock().expect("lock") = Some((
                endpoint.to_owned(),
                args.clone(),
                principal.clone(),
                rpc_id.to_owned(),
            ));
            (self.reply)()
        }
    }

    /// A reader that answers one contribution (or fails).
    struct ScriptedReader {
        reply: Result<ResourceSource, String>,
        calls: Mutex<usize>,
    }

    impl ScriptedReader {
        fn failing() -> Self {
            Self {
                reply: Err("reader unavailable".to_owned()),
                calls: Mutex::new(0),
            }
        }
        fn calls(&self) -> usize {
            *self.calls.lock().expect("lock")
        }
    }

    impl ResourceReader for ScriptedReader {
        fn read(&self, _reader: &ReaderRef, _args: &[Value]) -> Result<ResourceSource, String> {
            *self.calls.lock().expect("lock") += 1;
            self.reply.clone()
        }
    }

    fn owner_peer() -> Value {
        json!({"id": "p1", "principal": "owner", "interactions": "answer"})
    }

    fn remote_peer() -> Value {
        json!({"id": "p2", "principal": "session", "interactions": "none"})
    }

    fn envelope(rpc_id: &str, method: &str, args: &Value) -> Value {
        json!({"type": "client-request", "rpcId": rpc_id, "method": method, "payload": {"args": args}})
    }

    fn post(path: &str, body: &Value) -> RouteRequest {
        RouteRequest {
            method: "POST".to_owned(),
            path: path.to_owned(),
            query: String::new(),
            headers: vec![(
                "content-type".to_owned(),
                "application/json; charset=utf-8".to_owned(),
            )],
            body: fr_wire::base64::encode_base64(
                serde_json::to_vec(body).expect("encode").as_slice(),
            ),
            peer: Some(owner_peer()),
        }
    }

    fn call(path: &str, body: &Value) -> RouteRequest {
        post(path, body)
    }

    fn reply_json(outcome: SeatOutcome) -> Value {
        let SeatOutcome::Reply(reply) = outcome;
        let bytes = fr_wire::base64::decode_base64(&reply.body).expect("base64");
        serde_json::from_slice(&bytes).expect("json")
    }

    fn reply_status(outcome: SeatOutcome) -> u16 {
        let SeatOutcome::Reply(reply) = outcome;
        reply.status
    }

    // ---- rpc-seat: /api 座位与信封 ---------------------------------------

    #[test]
    fn rpc_seat_rejects_non_post_and_malformed_endpoints() {
        let registry = Registry::list();
        let descriptors = registry.lookup();
        let decider = ScriptedDecider::allow();
        let caller = ScriptedCaller::ok(json!({}));
        let reader = ScriptedReader::failing();
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };
        let body = envelope("r1", "session/list", &json!({"sessionId": "s"}));

        let mut request = call("/api/session/list", &body);
        request.method = "GET".to_owned();
        assert_eq!(reply_status(serve(&seat, &request)), 404);

        for path in [
            "/api/session//list",
            "/api/session/../list",
            "/api/ses sion/list",
        ] {
            let request = call(path, &body);
            assert_eq!(reply_status(serve(&seat, &request)), 404, "{path}");
        }
        assert_eq!(
            caller.calls(),
            0,
            "a refused seat never reaches the adapter"
        );
    }

    #[test]
    fn rpc_seat_answers_415_and_400_for_media_type_and_body() {
        let registry = Registry::list();
        let descriptors = registry.lookup();
        let decider = ScriptedDecider::allow();
        let caller = ScriptedCaller::ok(json!({}));
        let reader = ScriptedReader::failing();
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };

        let mut wrong_type = call(
            "/api/session/list",
            &envelope("r1", "session/list", &json!({})),
        );
        wrong_type.headers = vec![("content-type".to_owned(), "text/plain".to_owned())];
        let SeatOutcome::Reply(reply) = serve(&seat, &wrong_type);
        assert_eq!(reply.status, 415);
        assert_eq!(
            fr_wire::base64::decode_base64(&reply.body).expect("b"),
            b"content type must be application/json"
        );

        let mut bad_body = call(
            "/api/session/list",
            &envelope("r1", "session/list", &json!({})),
        );
        bad_body.body = fr_wire::base64::encode_base64(b"not json");
        assert_eq!(reply_status(serve(&seat, &bad_body)), 400);
    }

    #[test]
    fn invalid_envelopes_answer_an_error_envelope_with_the_rpc_id() {
        let registry = Registry::list();
        let descriptors = registry.lookup();
        let decider = ScriptedDecider::allow();
        let caller = ScriptedCaller::ok(json!({}));
        let reader = ScriptedReader::failing();
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };
        // A missing `type`, a wrong `type`, a numeric `rpcId`, and a missing
        // `payload` all fall out as `gateway/bad-request` with issues. An extra
        // top-level key is NOT an error (dsh's zod envelope strips it).
        let bodies = [
            json!({"rpcId": "r1", "method": "session/list", "payload": {"args": {}}}),
            json!({"type": "server-response", "rpcId": "r1", "method": "session/list", "payload": {"args": {}}}),
            json!({"type": "client-request", "rpcId": 7, "method": "session/list", "payload": {"args": {}}}),
            json!({"type": "client-request", "rpcId": "r1", "method": "session/list"}),
        ];
        for body in bodies {
            let value = reply_json(serve(&seat, &call("/api/session/list", &body)));
            assert_eq!(value["result"]["ok"], false, "{body}");
            assert_eq!(
                value["result"]["error"]["code"], "gateway/bad-request",
                "{body}"
            );
            assert!(
                value["result"]["error"]["details"]["issues"]
                    .as_array()
                    .is_some_and(|issues| !issues.is_empty()),
                "{body}"
            );
        }
        // A usable rpcId is echoed; an unusable one becomes `invalid-request`.
        let echoed = reply_json(serve(
            &seat,
            &call(
                "/api/session/list",
                &json!({"type": "client-request", "rpcId": "keep-me", "method": "session/list", "payload": {}}),
            ),
        ));
        assert_eq!(echoed["rpcId"], "keep-me");
        let fallback = reply_json(serve(
            &seat,
            &call("/api/session/list", &json!({"rpcId": 7})),
        ));
        assert_eq!(fallback["rpcId"], "invalid-request");
        // An unknown top-level key is stripped, not refused (dsh zod envelope).
        let tolerant = reply_json(serve(
            &seat,
            &call(
                "/api/session/list",
                &json!({"type": "client-request", "rpcId": "keep", "method": "session/list", "payload": {"args": {"sessionId": "s"}}, "clientVersion": 2}),
            ),
        ));
        assert_eq!(tolerant["result"]["ok"], true, "{tolerant}");
        assert_eq!(
            caller.calls(),
            1,
            "the tolerant envelope reaches the adapter"
        );
    }

    #[test]
    fn envelope_method_must_match_the_endpoint() {
        let registry = Registry::list();
        let descriptors = registry.lookup();
        let decider = ScriptedDecider::allow();
        let caller = ScriptedCaller::ok(json!({}));
        let reader = ScriptedReader::failing();
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };
        let body = envelope("r1", "session/events", &json!({"sessionId": "s"}));
        let value = reply_json(serve(&seat, &call("/api/session/list", &body)));
        assert_eq!(value["result"]["error"]["code"], "gateway/bad-request");
        assert_eq!(
            value["result"]["error"]["message"],
            "method \"session/events\" does not match endpoint \"session/list\""
        );
        assert_eq!(caller.calls(), 0);
    }

    // ---- schema-gate: 描述符与参数校验 -----------------------------------

    #[test]
    fn exact_named_args_reject_extra_and_report_the_first_bad_field() {
        let registry = Registry::list();
        let descriptors = registry.lookup();
        let decider = ScriptedDecider::allow();
        let caller = ScriptedCaller::ok(json!({"items": []}));
        let reader = ScriptedReader::failing();
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };

        // A declared-and-valid argument reaches the adapter unmodified.
        let ok = serve(
            &seat,
            &call(
                "/api/session/list",
                &envelope("r1", "session/list", &json!({"sessionId": "s"})),
            ),
        );
        assert_eq!(reply_json(ok)["result"]["ok"], true);
        let (_, args, _, _) = caller.last().expect("adapter called");
        assert_eq!(args, json!({"sessionId": "s"}));

        // An undeclared field is refused `gateway/arguments-invalid` (dsh
        // `assertExactArguments` rejects the key set, it does not strip).
        let extra = reply_json(serve(
            &seat,
            &call(
                "/api/session/list",
                &envelope("r1", "session/list", &json!({"sessionId": "s", "extra": 1})),
            ),
        ));
        assert_eq!(
            extra["result"]["error"]["code"], "gateway/arguments-invalid",
            "{extra}"
        );
        assert_eq!(extra["result"]["error"]["details"]["field"], "extra");

        // A missing required key is a key-set failure (`arguments-invalid`); a
        // present-but-wrong-typed value is a schema failure (`input-invalid`);
        // both name the field.
        let missing = reply_json(serve(
            &seat,
            &call(
                "/api/session/list",
                &envelope("r2", "session/list", &json!({})),
            ),
        ));
        assert_eq!(
            missing["result"]["error"]["code"],
            "gateway/arguments-invalid"
        );
        assert_eq!(missing["result"]["error"]["details"]["field"], "sessionId");
        let mistyped = reply_json(serve(
            &seat,
            &call(
                "/api/session/list",
                &envelope("r3", "session/list", &json!({"sessionId": 7})),
            ),
        ));
        assert_eq!(mistyped["result"]["error"]["code"], "gateway/input-invalid");
        assert_eq!(mistyped["result"]["error"]["details"]["field"], "sessionId");

        // A non-object `args` is `gateway/arguments-invalid`.
        let non_object = serve(
            &seat,
            &call(
                "/api/session/list",
                &json!({"type": "client-request", "rpcId": "r3", "method": "session/list", "payload": {"args": []}}),
            ),
        );
        let value = reply_json(non_object);
        // A malformed payload rides a plain error (dsh `remoteRequest` →
        // `gateway/internal`), not the envelope's `bad-request`.
        assert_eq!(value["result"]["error"]["code"], "gateway/internal");
        assert_eq!(
            value["result"]["error"]["message"],
            "Remote payload must contain exactly one plain-object args field"
        );
    }

    #[test]
    fn unknown_endpoint_and_mode_mismatch_are_refused() {
        let registry = Registry::list();
        let descriptors = registry.lookup();
        let decider = ScriptedDecider::allow();
        let caller = ScriptedCaller::ok(json!({}));
        let reader = ScriptedReader::failing();
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };
        let unknown = reply_json(serve(
            &seat,
            &call(
                "/api/session/bogus",
                &envelope("r1", "session/bogus", &json!({})),
            ),
        ));
        assert_eq!(
            unknown["result"]["error"]["code"],
            "gateway/invocation-unavailable"
        );

        let mut stream = list_descriptor();
        stream.mode = Mode::Stream;
        let stream_registry = Registry::with([stream]);
        let stream_lookup = stream_registry.lookup();
        let seat = Seat {
            descriptors: stream_lookup,
            decider: &decider,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };
        let mismatch = reply_json(serve(
            &seat,
            &call(
                "/api/session/list",
                &envelope("r2", "session/list", &json!({"sessionId": "s"})),
            ),
        ));
        assert_eq!(
            mismatch["result"]["error"]["code"],
            "gateway/signature-invalid"
        );
        assert_eq!(caller.calls(), 0);
    }

    // ---- access: 决策顺序与 fail-closed ---------------------------------

    #[test]
    fn owner_calls_never_consult_the_policy() {
        let registry = Registry::list();
        let descriptors = registry.lookup();
        let decider = ScriptedDecider::allow();
        let caller = ScriptedCaller::ok(json!({"items": []}));
        let reader = ScriptedReader::failing();
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };
        assert_eq!(
            reply_json(serve(
                &seat,
                &call(
                    "/api/session/list",
                    &envelope("r1", "session/list", &json!({"sessionId": "s"}))
                ),
            ))["result"]["ok"],
            true
        );
        assert_eq!(caller.calls(), 1);
        assert_eq!(decider.calls(), 0, "the owner never consults the policy");
    }

    #[test]
    fn non_owner_decisions_fail_closed() {
        let registry = Registry::list();
        let descriptors = registry.lookup();
        let reader = ScriptedReader::failing();
        let caller = ScriptedCaller::ok(json!({}));
        let body = envelope("r1", "session/list", &json!({"sessionId": "s"}));

        // The unreachable policy refuses without reaching the adapter.
        let failing = FailingDecider(Mutex::new(0));
        let seat = Seat {
            descriptors,
            decider: &failing,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };
        let mut request = call("/api/session/list", &body);
        request.peer = Some(remote_peer());
        let value = reply_json(serve(&seat, &request));
        assert_eq!(value["result"]["error"]["code"], "remote-access/denied");
        assert_eq!(
            value["result"]["error"]["details"]["reason"],
            "policy-failed"
        );
        assert_eq!(caller.calls(), 0);

        // A policy deny carries the action and reason.
        let deny = ScriptedDecider::deny("no-grant");
        let seat = Seat {
            descriptors,
            decider: &deny,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };
        let value = reply_json(serve(&seat, &request));
        assert_eq!(value["result"]["error"]["code"], "remote-access/denied");
        assert_eq!(
            value["result"]["error"]["details"]["action"],
            "session/list"
        );
        assert_eq!(value["result"]["error"]["details"]["reason"], "no-grant");
        assert_eq!(caller.calls(), 0, "a denied call reaches no adapter");

        // An allow reaches the adapter once.
        let allow = ScriptedDecider::allow();
        let seat = Seat {
            descriptors,
            decider: &allow,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };
        assert_eq!(reply_json(serve(&seat, &request))["result"]["ok"], true);
        assert_eq!(caller.calls(), 1);
    }

    #[test]
    fn argument_validation_precedes_the_access_decision() {
        let registry = Registry::list();
        let descriptors = registry.lookup();
        let decider = ScriptedDecider::allow();
        let caller = ScriptedCaller::ok(json!({}));
        let reader = ScriptedReader::failing();
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };
        let mut request = call(
            "/api/session/list",
            &envelope("r1", "session/list", &json!({})),
        );
        request.peer = Some(remote_peer());
        let value = reply_json(serve(&seat, &request));
        // An empty args object fails the key set (`arguments-invalid`); either
        // way validation precedes the policy ask.
        assert_eq!(
            value["result"]["error"]["code"],
            "gateway/arguments-invalid"
        );
        assert_eq!(decider.calls(), 0, "validation precedes the policy ask");
        assert_eq!(caller.calls(), 0);
    }

    #[test]
    fn unresolvable_resource_reader_denies_without_asking_policy() {
        let mut descriptor = list_descriptor();
        descriptor.resources = Some(ReaderRef {
            service: "reader".to_owned(),
            method: 1,
        });
        let registry = Registry::with([descriptor]);
        let descriptors = registry.lookup();
        let decider = ScriptedDecider::allow();
        let caller = ScriptedCaller::ok(json!({}));
        let reader = ScriptedReader::failing();
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };
        let mut request = call(
            "/api/session/list",
            &envelope("r1", "session/list", &json!({"sessionId": "s"})),
        );
        request.peer = Some(remote_peer());
        let value = reply_json(serve(&seat, &request));
        assert_eq!(value["result"]["error"]["code"], "remote-access/denied");
        assert_eq!(
            value["result"]["error"]["details"]["reason"],
            "resource-invalid"
        );
        assert_eq!(reader.calls(), 1);
        assert_eq!(decider.calls(), 0, "invalid resources never reach a policy");
        assert_eq!(caller.calls(), 0);
    }

    #[test]
    fn a_request_without_an_admitted_peer_is_refused() {
        let registry = Registry::list();
        let descriptors = registry.lookup();
        let decider = ScriptedDecider::allow();
        let caller = ScriptedCaller::ok(json!({}));
        let reader = ScriptedReader::failing();
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };
        let mut request = call(
            "/api/session/list",
            &envelope("r1", "session/list", &json!({"sessionId": "s"})),
        );
        request.peer = None;
        let value = reply_json(serve(&seat, &request));
        assert_eq!(value["result"]["error"]["code"], "gateway/peer-disposed");
        assert_eq!(caller.calls(), 0);
    }

    // ---- dispatch: 派发与结果投影 ---------------------------------------

    #[test]
    fn dispatch_carries_the_endpoint_and_the_validated_arguments() {
        let registry = Registry::list();
        let descriptors = registry.lookup();
        let decider = ScriptedDecider::allow();
        let caller = ScriptedCaller::ok(json!({"items": []}));
        let reader = ScriptedReader::failing();
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };
        let _ = serve(
            &seat,
            &call(
                "/api/session/list",
                &envelope("rpc-1", "session/list", &json!({"sessionId": "s"})),
            ),
        );
        let (endpoint, args, principal, rpc_id) = caller.last().expect("adapter called");
        assert_eq!(endpoint, "session/list");
        assert_eq!(args, json!({"sessionId": "s"}));
        assert!(principal.is_owner());
        assert_eq!(rpc_id, "rpc-1");
    }

    #[test]
    fn a_void_result_carries_no_value_key() {
        let registry = Registry::list();
        let descriptors = registry.lookup();
        let decider = ScriptedDecider::allow();
        let caller = ScriptedCaller::void();
        let reader = ScriptedReader::failing();
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };
        let SeatOutcome::Reply(reply) = serve(
            &seat,
            &call(
                "/api/session/list",
                &envelope("r1", "session/list", &json!({"sessionId": "s"})),
            ),
        );
        let text = fr_wire::base64::decode_base64(&reply.body).expect("b");
        let text = String::from_utf8_lossy(&text);
        assert!(
            !text.contains("\"value\""),
            "a void result omits the value key: {text}"
        );
        assert!(text.contains("\"ok\":true"));
    }

    #[test]
    fn attachments_project_as_multipart_with_metadata_and_bytes_parts() {
        let registry = Registry::list();
        let descriptors = registry.lookup();
        let decider = ScriptedDecider::allow();
        let caller = ScriptedCaller {
            reply: Box::new(|| {
                let result = RpcResult::Ok(fr_wire::web_rpc::RpcSuccess {
                    ok: true,
                    value: Some(json!({})),
                    attachments: Some(vec![fr_wire::web_rpc::RpcAttachment::new(
                        vec![json!("data")],
                        b"\x00\x01\x02",
                    )]),
                });
                Ok(result)
            }),
            calls: Mutex::new(0),
            last: Mutex::new(None),
        };
        let reader = ScriptedReader::failing();
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &caller,
            reader: &reader,
            event_result: None,
        };
        let SeatOutcome::Reply(reply) = serve(
            &seat,
            &call(
                "/api/session/list",
                &envelope("r1", "session/list", &json!({"sessionId": "s"})),
            ),
        );
        let content_type = reply.header("content-type").expect("content type");
        assert!(
            content_type.starts_with("multipart/form-data; boundary="),
            "{content_type}"
        );
        let body = fr_wire::base64::decode_base64(&reply.body).expect("b");
        let text = String::from_utf8_lossy(&body).into_owned();
        assert!(text.contains("name=\"metadata\""), "{text}");
        assert!(text.contains("\"part\":\"bytes-0\""), "{text}");
        assert!(text.contains("\"codec\":\"bytes\""), "{text}");
        // The byte part carries the raw bytes exactly.
        let marker = "name=\"bytes-0\"\r\n\r\n";
        let start = text.find(marker).expect("bytes part") + marker.len();
        assert_eq!(&body[start..start + 3], b"\x00\x01\x02");
    }

    #[test]
    fn adapter_failures_and_business_errors_are_reported_verbatim() {
        let registry = Registry::list();
        let descriptors = registry.lookup();
        let decider = ScriptedDecider::allow();
        let reader = ScriptedReader::failing();
        let body = envelope("r1", "session/list", &json!({"sessionId": "s"}));

        // A business error is passed through unchanged.
        let business = ScriptedCaller::business(RpcError::new("session/x", "m", json!({"k": 1})));
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &business,
            reader: &reader,
            event_result: None,
        };
        let value = reply_json(serve(&seat, &call("/api/session/list", &body)));
        assert_eq!(value["result"]["error"]["code"], "session/x");
        assert_eq!(value["result"]["error"]["details"]["k"], 1);

        // A provider-side transport failure is `gateway/service-unavailable`.
        let unavailable = ScriptedCaller::failing(RpcError::at_endpoint(
            "gateway/service-unavailable",
            "session/list",
            "adapter unreachable",
        ));
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &unavailable,
            reader: &reader,
            event_result: None,
        };
        let value = reply_json(serve(&seat, &call("/api/session/list", &body)));
        assert_eq!(
            value["result"]["error"]["code"],
            "gateway/service-unavailable"
        );

        // An internal failure is `gateway/internal`.
        let internal = ScriptedCaller::failing(RpcError::at_endpoint(
            "gateway/internal",
            "session/list",
            "adapter replied a malformed document",
        ));
        let seat = Seat {
            descriptors,
            decider: &decider,
            caller: &internal,
            reader: &reader,
            event_result: None,
        };
        let value = reply_json(serve(&seat, &call("/api/session/list", &body)));
        assert_eq!(value["result"]["error"]["code"], "gateway/internal");
    }

    // ---- path shape ------------------------------------------------------

    #[test]
    fn endpoint_from_path_enforces_two_allowed_segments() {
        assert_eq!(
            endpoint_from_path("/api/session/list").as_deref(),
            Some("session/list")
        );
        assert_eq!(endpoint_from_path("/api/session//list"), None);
        assert_eq!(endpoint_from_path("/api/session/../list"), None);
        assert_eq!(endpoint_from_path("/api/ses sion/list"), None);
        assert_eq!(endpoint_from_path("/api/a/b/c"), None);
        assert_eq!(endpoint_from_path("/api"), None);
        assert_eq!(endpoint_from_path("/other"), None);
    }

    /// Keeps the `Resource` import used (the descriptor-invalid arm builds one).
    #[test]
    fn global_resource_is_the_single_default() {
        assert_eq!(Resource::global().kind, "global");
    }
}
