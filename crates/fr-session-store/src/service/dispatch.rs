use super::{
    METHOD_DERIVE_MESSAGES, METHOD_PERSISTED_CAPABILITIES, METHOD_PERSISTED_COLD_APPEND,
    METHOD_PERSISTED_COLD_READ, METHOD_PERSISTED_DELETE, METHOD_PERSISTED_EXPORT_TEXT,
    METHOD_PERSISTED_IDENTITY, METHOD_PERSISTED_LIST, METHOD_PERSISTED_REQUEST_HEADER,
    METHOD_PERSISTED_RESERVATION_DELETE, METHOD_PERSISTED_RESERVATION_RELEASE,
    METHOD_PERSISTED_RESERVE_DELETION, METHOD_PERSISTED_STAT, METHOD_REQUEST_CONTEXT,
    METHOD_REQUEST_HEADER, METHOD_SESSION_APPEND, METHOD_SESSION_CREATE, METHOD_SESSION_DISPOSE,
    METHOD_SESSION_DRAIN, METHOD_SESSION_FLUSH, METHOD_SESSION_FORK, METHOD_SESSION_FORK_SEED,
    METHOD_SESSION_READ, METHOD_SESSION_RESTORE, METHOD_SESSION_RESUME, METHOD_SURFACE_GENERATION,
    METHOD_SYSTEM_NODES, METHOD_TOOL_HISTORY, SessionService, decode_append, projected_read_event,
    service_create, service_dispose, service_fork, service_fork_seed, service_restore,
    service_resume,
};
use fr_session::session::SurfaceIntent;
use fr_session_data_persisted::persist::PersistError;
use fr_session_data_persisted::persist::tracker::lock;
use fr_wire::event::SessionEvent;
use fr_wire::event::SessionEventData;
use fr_wire::event::SessionHeader;
use fr_wire::ids::SessionId;
use std::collections::HashMap;

/// The methods' shared request decode helpers. Unknown payload keys are
/// ignored (the fabric envelope is fr-authored; extension stays additive).
pub(super) fn require_str(request: &serde_json::Value, key: &str) -> Result<String, String> {
    request
        .get(key)
        .and_then(serde_json::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| format!("session service payload requires string {key}"))
}

pub(super) fn require_id(request: &serde_json::Value, key: &str) -> Result<SessionId, String> {
    require_str(request, key).map(SessionId::new)
}

pub(super) fn optional_id(
    request: &serde_json::Value,
    key: &str,
) -> Result<Option<SessionId>, String> {
    match request.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(|raw| Some(SessionId::new(raw)))
            .ok_or_else(|| format!("session service payload field {key} must be a string")),
    }
}

pub(super) fn optional_u64(request: &serde_json::Value, key: &str) -> Result<Option<u64>, String> {
    match request.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => value.as_u64().map(Some).ok_or_else(|| {
            format!("session service payload field {key} must be a non-negative safe integer")
        }),
    }
}

pub(super) fn optional_str(
    request: &serde_json::Value,
    key: &str,
) -> Result<Option<String>, String> {
    match request.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => value
            .as_str()
            .map(|text| Some(text.to_owned()))
            .ok_or_else(|| format!("session service payload field {key} must be a string")),
    }
}

pub(super) fn optional_bool(
    request: &serde_json::Value,
    key: &str,
) -> Result<Option<bool>, String> {
    match request.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => value
            .as_bool()
            .map(Some)
            .ok_or_else(|| format!("session service payload field {key} must be a boolean")),
    }
}

pub(super) fn optional_string_list(
    request: &serde_json::Value,
    key: &str,
) -> Result<Option<Vec<String>>, String> {
    match request.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => {
            let Some(items) = value.as_array() else {
                return Err(format!(
                    "session service payload field {key} must be an array of strings"
                ));
            };
            items
                .iter()
                .map(|item| {
                    item.as_str().map(str::to_owned).ok_or_else(|| {
                        format!("session service payload field {key} must be an array of strings")
                    })
                })
                .collect::<Result<Vec<_>, _>>()
                .map(Some)
        }
    }
}

pub(super) fn optional_data_fields(
    request: &serde_json::Value,
    key: &str,
) -> Result<Option<std::collections::BTreeMap<String, Vec<String>>>, String> {
    match request.get(key) {
        None | Some(serde_json::Value::Null) => Ok(None),
        Some(value) => serde_json::from_value(value.clone()).map(Some).map_err(|error| {
            format!(
                "session service payload field {key} must map event types to arrays of strings: {error}"
            )
        }),
    }
}

/// Encodes one reply value into wire bytes (the fallback for arms whose
/// payload is small or already a `Value`; the hot read arms serialize their
/// borrowed typed data directly and never build a tree).
pub(super) fn reply_bytes(value: &serde_json::Value, context: &str) -> Result<Vec<u8>, String> {
    serde_json::to_vec(value).map_err(|error| format!("{context} reply encode failed: {error}"))
}

/// Encodes a typed reply directly (no intermediate `Value` tree, the same
/// single-pass discipline `service_read` applies to its borrowed slice).
pub(super) fn encode_reply<T: serde::Serialize>(
    value: &T,
    context: &str,
) -> Result<Vec<u8>, String> {
    serde_json::to_vec(value).map_err(|error| format!("{context} reply encode failed: {error}"))
}

#[derive(serde::Deserialize)]
#[serde(rename_all = "camelCase")]
struct AppendWire<'a> {
    id: &'a str,
    #[serde(rename = "type")]
    type_name: &'a str,
    #[serde(borrow)]
    data: &'a serde_json::value::RawValue,
    #[serde(default)]
    surface_op: Option<fr_wire::event::SurfaceOp>,
    #[serde(default)]
    source_event_seqs: Option<Vec<fr_wire::ids::SessionSeq>>,
    #[serde(default)]
    item_id: Option<&'a str>,
}

#[derive(serde::Serialize)]
struct AppendWireReply<'a> {
    event: &'a SessionEvent,
}

/// Typed fast path for `session.append`: the event payload is decoded from
/// its raw JSON slice directly, so the per-step event stream never builds an
/// intermediate `Value` tree on either side of the session wire.
pub(super) fn service_append_wire(
    service: &mut SessionService,
    payload: &[u8],
) -> Result<Vec<u8>, String> {
    let Ok(wire) = serde_json::from_slice::<AppendWire<'_>>(payload) else {
        // Keep the original value-path error texts for malformed envelopes.
        let request: serde_json::Value = serde_json::from_slice(payload)
            .map_err(|error| format!("session service payload must be JSON: {error}"))?;
        return service_append_value(service, &request);
    };
    if wire.type_name == "agent/inbox/spliced" && wire.item_id.is_some() {
        let request: serde_json::Value = serde_json::from_slice(payload)
            .map_err(|error| format!("session service payload must be JSON: {error}"))?;
        return service_inbox_steer(service, &request);
    }
    let id = SessionId::new(wire.id);
    let time = (service.clock)();
    if fr_session::admission::is_plugin_record_type(wire.type_name) {
        if wire.surface_op.is_some() || wire.source_event_seqs.is_some() {
            return Err(format!(
                "plugin record \"{}\" cannot carry surface metadata",
                wire.type_name
            ));
        }
        let data: serde_json::Value =
            serde_json::from_str(wire.data.get()).map_err(|error| error.to_string())?;
        let serde_json::Value::Object(object) = data else {
            return Err("plugin record data must be a JSON object".to_owned());
        };
        service
            .store
            .append_record(&id, time, wire.type_name, serde_json::Value::Object(object))
            .map_err(|error| error.to_string())?;
    } else {
        let data = if let Ok(data) = SessionEventData::from_raw_json(wire.type_name, wire.data) {
            data
        } else {
            // Re-run the value decoder on malformed payloads so refusal
            // messages stay byte-identical to the original path.
            let value: serde_json::Value =
                serde_json::from_str(wire.data.get()).map_err(|error| error.to_string())?;
            SessionEventData::from_parts(wire.type_name, value)?
        };
        let intent = match (wire.surface_op, wire.source_event_seqs) {
            (Some(surface_op), source_event_seqs) => Some(SurfaceIntent {
                surface_op,
                source_event_seqs,
            }),
            (None, None) => None,
            (None, Some(_)) => {
                return Err(format!(
                    "session event \"{}\" cannot carry sourceEventSeqs without a surfaceOp",
                    wire.type_name
                ));
            }
        };
        if let Some(intent) = intent {
            service
                .store
                .append_surface(&id, time, data, intent)
                .map_err(|error| error.to_string())?;
        } else {
            service
                .store
                .append_log_only(&id, time, data)
                .map_err(|error| error.to_string())?;
        }
    }
    let committed = service
        .store
        .get(&id)
        .and_then(|session| session.events().last())
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    encode_reply(&AppendWireReply { event: committed }, "session append")
}

pub(super) fn service_append_value(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    if request.get("type").and_then(serde_json::Value::as_str) == Some("agent/inbox/spliced")
        && request
            .get("itemId")
            .and_then(serde_json::Value::as_str)
            .is_some()
    {
        return service_inbox_steer(service, request);
    }
    let (type_name, data_value, surface_op, source_event_seqs) = decode_append(request)?;
    let time = (service.clock)();
    if fr_session::admission::is_plugin_record_type(&type_name) {
        // dsh appendPluginRecord carries no surface parameter; a surface
        // field on the wire has no dsh shape and refuses.
        if surface_op.is_some() || source_event_seqs.is_some() {
            return Err(format!(
                "plugin record \"{type_name}\" cannot carry surface metadata"
            ));
        }
        let serde_json::Value::Object(object) = data_value else {
            return Err("plugin record data must be a JSON object".to_owned());
        };
        service
            .store
            .append_record(&id, time, &type_name, serde_json::Value::Object(object))
            .map_err(|error| error.to_string())?;
    } else {
        let data = SessionEventData::from_parts(&type_name, data_value)?;
        // `sourceEventSeqs` without `surfaceOp` has no dsh runtime shape
        // (the TS overload pair cannot express it) and refuses.
        let intent = match (surface_op, source_event_seqs) {
            (Some(surface_op), source_event_seqs) => Some(SurfaceIntent {
                surface_op,
                source_event_seqs,
            }),
            (None, None) => None,
            (None, Some(_)) => {
                return Err(format!(
                    "session event \"{type_name}\" cannot carry sourceEventSeqs without a surfaceOp"
                ));
            }
        };
        if let Some(intent) = intent {
            service
                .store
                .append_surface(&id, time, data, intent)
                .map_err(|error| error.to_string())?;
        } else {
            service
                .store
                .append_log_only(&id, time, data)
                .map_err(|error| error.to_string())?;
        }
    }
    let committed = service
        .store
        .get(&id)
        .and_then(|session| session.events().last())
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    // One-pass: the reply envelope wraps the borrowed event, serialized once.
    reply_bytes(&serde_json::json!({ "event": committed }), "session append")
}

pub(super) fn service_inbox_steer(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let item_id = require_str(request, "itemId")?;
    let message: fr_wire::message::Message = serde_json::from_value(
        request
            .get("message")
            .cloned()
            .ok_or_else(|| "inbox steer requires a message".to_owned())?,
    )
    .map_err(|error| format!("inbox steer message decode: {error}"))?;
    let time = (service.clock)();
    let mut state = fr_wire::inbox::InboxState::default();
    let Some(session) = service.store.get(&id) else {
        return Err(format!("session \"{id}\" not live"));
    };
    for event in session.events() {
        let SessionEventData::Unknown(unknown) = &event.data else {
            continue;
        };
        if unknown.type_name != "agent/inbox/spliced" {
            continue;
        }
        let splice: fr_wire::inbox::InboxSplice =
            serde_json::from_value(serde_json::Value::Object(unknown.data.clone()))
                .map_err(|error| format!("inbox steer splice decode: {error}"))?;
        state = fr_wire::inbox::fold_inbox(&state, event.seq.get(), &splice)
            .map_err(|error| error.to_string())?;
    }
    let index = state
        .next_turn
        .iter()
        .position(|row| fr_wire::inbox::message_id(row).is_some_and(|id| id.as_str() == item_id))
        .ok_or_else(|| format!("inbox occurrence \"{item_id}\" not found"))?;
    if state.next_turn[index] != message {
        return Err("inbox steer message differs from the pending occurrence".to_owned());
    }
    let remove = fr_wire::inbox::InboxSplice {
        target: fr_wire::inbox::InboxTarget::NextTurn,
        start: u64::try_from(index).map_err(|error| error.to_string())?,
        removed_count: Some(1),
        inserted: Vec::new(),
        outcome: None,
    };
    state = fr_wire::inbox::fold_inbox(&state, 0, &remove).map_err(|error| error.to_string())?;
    let insert = fr_wire::inbox::InboxSplice {
        target: fr_wire::inbox::InboxTarget::NextStep,
        start: u64::try_from(state.next_step.len()).map_err(|error| error.to_string())?,
        removed_count: None,
        inserted: vec![message],
        outcome: None,
    };
    fr_wire::inbox::fold_inbox(&state, 0, &insert).map_err(|error| error.to_string())?;
    let rows = vec![remove, insert]
        .into_iter()
        .map(|row| {
            let data = serde_json::to_value(row).map_err(|error| error.to_string())?;
            SessionEventData::from_parts("agent/inbox/spliced", data)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let committed = service
        .store
        .append_log_only_batch(&id, time, rows)
        .map_err(|error| error.to_string())?;
    reply_bytes(&serde_json::json!({ "events": committed }), "inbox steer")
}

pub(super) fn service_flush(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let participated = service
        .store
        .flush(&id)
        .map_err(|error| error.to_string())?;
    reply_bytes(
        &serde_json::json!({ "participated": participated }),
        "session flush",
    )
}

#[derive(serde::Serialize)]
struct DrainReply<'a> {
    records: Vec<DrainRecordWire<'a>>,
    cursors: serde_json::Map<String, serde_json::Value>,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct DrainRecordWire<'a> {
    session_id: &'a str,
    kind: &'a str,
    cursor: u64,
    payload: &'a serde_json::value::RawValue,
}

pub(super) fn service_drain(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let floors: HashMap<String, u64> = match request.get("cursors") {
        None | Some(serde_json::Value::Null) => HashMap::new(),
        Some(value) => {
            let Some(object) = value.as_object() else {
                return Err("cursors must be an object of session id to cursor".to_owned());
            };
            let mut floors = HashMap::with_capacity(object.len());
            for (session, cursor) in object {
                let cursor = cursor.as_u64().ok_or_else(|| {
                    format!(
                        "drain cursor for session \"{session}\" must be a non-negative safe integer"
                    )
                })?;
                floors.insert(session.clone(), cursor);
            }
            floors
        }
    };
    let (records, next) = lock(&service.outbound).drain(&floors);
    let wire: Vec<DrainRecordWire<'_>> = records
        .iter()
        .map(|record| DrainRecordWire {
            session_id: record.session.as_str(),
            kind: record.kind.as_str(),
            cursor: record.cursor,
            payload: record.payload.as_ref(),
        })
        .collect();
    encode_reply(
        &DrainReply {
            records: wire,
            cursors: next,
        },
        "session drain",
    )
}

pub(super) fn service_read(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let session = service
        .store
        .get(&id)
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    let events = session.events();
    let total = events.len();
    let total_u64 = u64::try_from(total).unwrap_or(u64::MAX);
    let from = optional_u64(request, "from")?.unwrap_or(0);
    let to = optional_u64(request, "to")?.unwrap_or(total_u64);
    if from > to || to > total_u64 {
        return Err(format!(
            "session read range {from}..{to} is outside the log (0..{total_u64})"
        ));
    }
    let from_index = usize::try_from(from).unwrap_or(usize::MAX);
    let to_index = usize::try_from(to).unwrap_or(usize::MAX);
    // Optional projections of the same read face:
    // - `includeEvents`/`includeSurface` let metadata consumers (header,
    //   liveness, seeding) skip serializing an unrelated transcript.
    // - `types` narrows the event slice to the named durable event types
    //   (the sandbox/approval facts only need their own small bookkeeping
    //   rows, never the assistant/tool bodies).
    let include_events = optional_bool(request, "includeEvents")?.unwrap_or(true);
    let include_surface = optional_bool(request, "includeSurface")?.unwrap_or(true);
    let types = optional_string_list(request, "types")?;
    let data_fields = optional_data_fields(request, "dataFields")?;
    let slice = &events[from_index..to_index];
    let selected: Option<Vec<&SessionEvent>> =
        (types.is_some() || data_fields.is_some()).then(|| {
            slice
                .iter()
                .filter(|event| {
                    types
                        .as_ref()
                        .is_none_or(|allowed| allowed.iter().any(|kind| kind == event.event_type()))
                })
                .collect()
        });
    let empty_events: &[SessionEvent] = &[];
    let empty_surface: &[fr_wire::ids::SessionSeq] = &[];
    let events_field = if !include_events {
        ReadEvents::Slice(empty_events)
    } else if let Some(fields) = &data_fields {
        ReadEvents::Values(
            selected
                .as_deref()
                .unwrap_or_default()
                .iter()
                .map(|event| projected_read_event(event, fields))
                .collect(),
        )
    } else if types.is_some() {
        ReadEvents::Filtered(selected.unwrap_or_default())
    } else {
        ReadEvents::Slice(slice)
    };
    // Serialize the borrowed typed slice in one pass: no intermediate
    // `Value` tree, no second traversal (bug.md R3). The reply shape is
    // byte-equivalent to the previous `json!` envelope.
    let reply = SessionReadReply {
        events: events_field,
        total: total_u64,
        header: session.header(),
        inherited_event_count: session.inherited_event_count(),
        surface: if include_surface {
            session.surface_nodes()
        } else {
            empty_surface
        },
    };
    serde_json::to_vec(&reply).map_err(|error| format!("session read reply encode failed: {error}"))
}

/// The wire reply of one live log slice (the dsh `Session.seq`/`eventAt`
/// read face; borrowed so the service serializes once with no tree).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SessionReadReply<'a> {
    pub(super) events: ReadEvents<'a>,
    pub(super) total: u64,
    pub(super) header: &'a SessionHeader,
    pub(super) inherited_event_count: u64,
    pub(super) surface: &'a [fr_wire::ids::SessionSeq],
}

/// The serialized event list: a direct borrowed slice for an unfiltered
/// read, or a borrowed reference list after the type filter.
#[derive(serde::Serialize)]
#[serde(untagged)]
pub(super) enum ReadEvents<'a> {
    Slice(&'a [SessionEvent]),
    Filtered(Vec<&'a SessionEvent>),
    Values(Vec<serde_json::Value>),
}

/// The `request-header` reply body.
#[derive(serde::Serialize)]
pub(super) struct RequestHeaderReply<'a> {
    pub(super) header: Option<&'a fr_wire::event::EpochHeader>,
}

/// The `tool-history` reply body.
#[derive(serde::Serialize)]
pub(super) struct ToolHistoryReply<'a> {
    pub(super) history: std::borrow::Cow<'a, fr_wire::call_config::ToolHistory>,
}

/// The `derive-messages` reply body.
#[derive(serde::Serialize)]
pub(super) struct DeriveMessagesReply<'a> {
    pub(super) messages: Vec<&'a fr_wire::message::Message>,
}

/// The `request-context` reply body.
#[derive(serde::Serialize)]
pub(super) struct RequestContextReply<'a> {
    pub(super) context: Option<&'a fr_wire::event::RequestContextData>,
}

/// The `system-nodes` reply body.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct SystemNodesReply<'a> {
    pub(super) events: Vec<&'a SessionEvent>,
    /// Whether the session surface has no nodes at all (the first
    /// system-prompt commitment reserves a head only then).
    pub(super) surface_empty: bool,
}

/// Serves one live session's latest request-header snapshot (the dsh
/// `session.requestHeader()`; the fold is incremental on the session).
pub(super) fn service_request_header(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let session = service
        .store
        .get_mut(&id)
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    let header = session.request_header_ref();
    encode_reply(&RequestHeaderReply { header }, "request-header")
}

/// Serves one live session's folded tool declaration history (the dsh
/// `session.toolHistory()` in-process read): the projection folds
/// incrementally as events commit, so this read is a snapshot clone
/// (the driver asks once per request assembly).
pub(super) fn service_tool_history(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let session = service
        .store
        .get(&id)
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    let history = session.tool_history_snapshot();
    encode_reply(&ToolHistoryReply { history }, "tool-history")
}

/// Serves one live session's surface content generation (the dsh
/// `session.surfaceGeneration` read).
pub(super) fn service_surface_generation(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let session = service
        .store
        .get(&id)
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    reply_bytes(
        &serde_json::json!({ "generation": session.content_generation() }),
        "surface-generation",
    )
}

/// Serves one live session's derived message projection (the dsh
/// `session.deriveMessages()` read; the cached fold lives on the
/// session).
pub(super) fn service_derive_messages(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let session = service
        .store
        .get_mut(&id)
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    // The derived projection borrows from the session; serialize the message
    // list in one pass (the `messages` array wraps borrowed typed values).
    let messages = session.derive_messages();
    encode_reply(&DeriveMessagesReply { messages }, "derive-messages")
}

/// Serves one live session's last `request/context` event, folded
/// incrementally on the session (fr-own arm; the driver compares it per
/// request assembly — bug.md R1).
pub(super) fn service_request_context(
    service: &mut SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let session = service
        .store
        .get_mut(&id)
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    let context = session.request_context();
    encode_reply(&RequestContextReply { context }, "request-context")
}

/// Serves one live session's surviving `system/message` surface nodes in
/// surface order (fr-own arm; the system-prompt projection folds these —
/// bug.md R1). Only the system nodes cross the wire, never the
/// user/assistant/tool-result transcript, so the per-step read stays small
/// regardless of conversation size.
pub(super) fn service_system_nodes(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let session = service
        .store
        .get(&id)
        .ok_or_else(|| format!("session \"{id}\" is not live in this store"))?;
    let surface = session.surface_events();
    let surface_empty = surface.is_empty();
    let events: Vec<&SessionEvent> = surface
        .into_iter()
        .map(|(_seq, event)| event)
        .filter(|event| matches!(event.data, SessionEventData::SystemMessage(_)))
        .collect();
    encode_reply(
        &SystemNodesReply {
            events,
            surface_empty,
        },
        "system-nodes",
    )
}

/// Serves the stored-session listing (the session-query corpus's
/// persisted face): header rows in backend listing order, `formatStatus`
/// omitted (the v4-only artifact has no migration state).
///
/// # Errors
///
/// Returns the listing failure text the host surfaces as `STATUS_FAILED`.
pub(super) fn service_persisted_identity(service: &SessionService) -> Result<Vec<u8>, String> {
    reply_bytes(
        &serde_json::json!({ "persistenceId": service.provider().persistence_id() }),
        "persisted-identity",
    )
}

/// Serves one stored session's immutable header by identity (the dsh
/// `persistence.stat` single-record read): absence answers the empty
/// object, a corrupt artifact carries the cold-read error prefix.
pub(super) fn service_persisted_stat(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    match service
        .provider()
        .stat(&id)
        .map_err(persisted_cold_read_text)?
    {
        Some(snapshot) => reply_bytes(
            &serde_json::json!({
                "header": snapshot.header,
                "revision": snapshot.revision,
            }),
            "persisted stat",
        ),
        None => reply_bytes(&serde_json::json!({}), "persisted stat absence"),
    }
}

pub(super) fn service_persisted_list(service: &SessionService) -> Result<Vec<u8>, String> {
    let snapshots = service
        .provider()
        .list()
        .map_err(|error| format!("session persistence listing failed: {error}"))?;
    let rows: Vec<serde_json::Value> = snapshots
        .iter()
        .map(|snapshot| {
            serde_json::json!({
                "header": snapshot.header,
                "revision": snapshot.revision,
            })
        })
        .collect();
    reply_bytes(&serde_json::json!({ "sessions": rows }), "persisted-list")
}

/// Serves one stored-session deletion (fr-own management method):
/// a live session or an open write handle refuses; absence answers
/// `{"deleted": false}`. Persisted subagent descendants are removed with
/// their parent so deleting a session never leaves unreachable artifacts.
pub(super) fn service_persisted_delete(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    // dsh `WorkspaceRegistry.deleteSession`: the capability check precedes
    // every write, so a backend without deletion refuses before any member
    // is touched.
    deletion_supported(service.provider().capabilities(), &id)?;
    if service.store.get(&id).is_some() || service.provider().has_writer(&id) {
        return Err(format!("session \"{id}\" is live and cannot be deleted"));
    }
    let mut targets = subagent_descendants(service, &id)?;
    targets.reverse();
    targets.push(id);
    for target in &targets {
        if service.store.get(target).is_some() || service.provider().has_writer(target) {
            return Err(format!(
                "session \"{target}\" is live and cannot be deleted"
            ));
        }
    }
    // Reserve every member first (descendants and root together, as dsh
    // does); a reservation refusal releases the ones already held.
    let mut reservations = Vec::with_capacity(targets.len());
    for target in &targets {
        match service.provider().reserve_deletion(target) {
            Ok(token) => reservations.push(token),
            Err(error) => {
                for token in reservations {
                    service.provider().reservation_release(&token);
                }
                return Err(reserve_refusal(target, error));
            }
        }
    }
    // Delete descendants first, the root last; release whatever remains.
    let mut deleted = false;
    let mut failure = None;
    for token in reservations {
        if failure.is_some() {
            service.provider().reservation_release(&token);
            continue;
        }
        match service.provider().reservation_delete(&token) {
            Ok(outcome) => deleted |= outcome,
            Err(error) => failure = Some(format!("session persistence delete failed: {error}")),
        }
    }
    if let Some(error) = failure {
        return Err(error);
    }
    reply_bytes(
        &serde_json::json!({ "deleted": deleted }),
        "persisted-delete",
    )
}

/// The dsh `SESSION_DELETE_UNSUPPORTED` gate: a backend reporting
/// `delete: false` refuses before anything is written. Visible to the
/// module's tests so the refusal is pinned without a non-deleting backend.
pub(super) fn deletion_supported(
    capabilities: fr_session::persist::SessionPersistenceCapabilities,
    id: &SessionId,
) -> Result<(), String> {
    if capabilities.delete {
        return Ok(());
    }
    Err(format!(
        "cannot delete session \"{}\": {}",
        id.as_str(),
        fr_session::persist::SessionPersistenceCapabilities::UNSUPPORTED_MESSAGE
    ))
}

/// Maps a reservation refusal to the wire error (a live or already
/// reserved session reads as such; anything else carries the backend text).
fn reserve_refusal(target: &SessionId, error: fr_session::persist::PersistError) -> String {
    match error {
        fr_session::persist::PersistError::AlreadyOwned(detail) => format!(
            "session \"{}\" is live or already reserved for deletion: {detail}",
            target.as_str()
        ),
        other => format!(
            "session persistence reserve failed for \"{}\": {other}",
            target.as_str()
        ),
    }
}

/// `{}` → `{"delete": bool}` (dsh `SessionPersistence.capabilities()`).
pub(super) fn service_persisted_capabilities(service: &SessionService) -> Result<Vec<u8>, String> {
    reply_bytes(
        &serde_json::json!({ "delete": service.provider().capabilities().delete }),
        "persisted-capabilities",
    )
}

/// `{id}` → `{"reservation": token}` (dsh `reserveDeletion()`).
pub(super) fn service_persisted_reserve_deletion(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    // dsh `reserveDeletion` throws `SESSION_DELETE_UNSUPPORTED` when the
    // backend reports `delete: false`, like the delete cascade.
    deletion_supported(service.provider().capabilities(), &id)?;
    let token = service
        .provider()
        .reserve_deletion(&id)
        .map_err(|error| reserve_refusal(&id, error))?;
    reply_bytes(
        &serde_json::json!({ "reservation": token }),
        "persisted-reserve-deletion",
    )
}

/// `{reservation}` → `{"deleted": bool}` (dsh
/// `SessionDeletionReservation.delete()`).
pub(super) fn service_persisted_reservation_delete(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let token = require_str(request, "reservation")?;
    let deleted = service
        .provider()
        .reservation_delete(&token)
        .map_err(|error| format!("session persistence reservation delete failed: {error}"))?;
    reply_bytes(
        &serde_json::json!({ "deleted": deleted }),
        "persisted-reservation-delete",
    )
}

/// `{reservation}` → `{"released": bool}` (dsh `release()`, idempotent).
pub(super) fn service_persisted_reservation_release(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let token = require_str(request, "reservation")?;
    reply_bytes(
        &serde_json::json!({ "released": service.provider().reservation_release(&token) }),
        "persisted-reservation-release",
    )
}

/// Stored subagent descendants of one session, parent-first by discovery.
fn subagent_descendants(
    service: &SessionService,
    root: &SessionId,
) -> Result<Vec<SessionId>, String> {
    let snapshots = service
        .provider()
        .list()
        .map_err(|error| format!("session persistence listing failed: {error}"))?;
    let mut frontier = vec![root.clone()];
    let mut descendants: Vec<SessionId> = Vec::new();
    while let Some(parent) = frontier.pop() {
        for snapshot in &snapshots {
            let header = &snapshot.header;
            if header.origin != Some(fr_wire::event::Origin::Subagent)
                || header.id == *root
                || descendants.contains(&header.id)
                || header.parent_session.as_ref() != Some(&parent)
            {
                continue;
            }
            descendants.push(header.id.clone());
            frontier.push(header.id.clone());
        }
    }
    Ok(descendants)
}

/// Serves one stored session's balanced cold read (the dsh
/// `readColdSessionLog` wire form): the stored events plus the
/// interrupted-turn closers, nothing written back. Absence answers the
/// omitted-log reply; corruption fails with the
/// `SessionPersistenceCorruptionError` text prefix (the dsh error-name
/// check's wire form — the session-query corpus classifies on it).
///
/// # Errors
///
/// Returns the persistence refusal or the encode failure text.
pub(super) fn service_persisted_cold_read(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let types = optional_string_list(request, "types")?;
    let loaded = if types.is_some() {
        // A filtered read projects a small subset of the log; populating the
        // cold cache with the full decoded log would pin tens of MB just to
        // serve one history-import pass.
        service
            .provider()
            .cold_read_with_revision_uncached(&id)
            .map_err(persisted_cold_read_text)?
    } else {
        service
            .provider()
            .cold_read_with_revision(&id)
            .map_err(persisted_cold_read_text)?
    };
    let Some((loaded, revision)) = loaded else {
        return reply_bytes(&serde_json::json!({}), "cold-read absence");
    };
    // Synthesize the interrupted-turn closers first; the common settled log
    // has none. A probe or a tail page that does not intersect the stored
    // prefix avoids copying the full log (bug.md R2: no per-call full-log
    // copy): only a page spanning the stored/closer boundary materializes
    // the requested slice.
    let closers = fr_session::repair::open_turn_closers(
        &loaded.events,
        fr_session::repair::OpenTurnCloseCause::Interrupted,
    )
    .map_err(|error| format!("cold read closer synthesis failed: {error}"))?;
    let total = u64::try_from(
        loaded
            .events
            .len()
            .checked_add(closers.len())
            .ok_or_else(|| "cold read event count overflow".to_owned())?,
    )
    .map_err(|error| format!("cold read event count overflow: {error}"))?;
    let from = optional_u64(request, "from")?.unwrap_or(0);
    let to = optional_u64(request, "to")?.unwrap_or(total);
    if from > to || to > total {
        return Err(format!(
            "persisted cold read range {from}..{to} is outside the log (0..{total})"
        ));
    }
    let include_events = optional_bool(request, "includeEvents")?.unwrap_or(true);
    let paged = request.get("from").is_some()
        || request.get("to").is_some()
        || request.get("includeEvents").is_some()
        || types.is_some();
    let from_index = usize::try_from(from).map_err(|error| error.to_string())?;
    let to_index = usize::try_from(to).map_err(|error| error.to_string())?;
    let stored_len = loaded.events.len();
    let mut balanced = Vec::new();
    let slice: &[SessionEvent] = if !include_events {
        &[]
    } else if closers.is_empty() {
        &loaded.events[from_index..to_index]
    } else if from_index >= stored_len {
        &closers[from_index - stored_len..to_index - stored_len]
    } else if to_index <= stored_len {
        &loaded.events[from_index..to_index]
    } else {
        balanced.extend_from_slice(&loaded.events[from_index..]);
        balanced.extend_from_slice(&closers[..to_index - stored_len]);
        &balanced
    };
    let filtered: Option<Vec<&SessionEvent>> = if include_events {
        types.as_ref().map(|allowed| {
            slice
                .iter()
                .filter(|event| allowed.iter().any(|kind| kind == event.event_type()))
                .collect()
        })
    } else {
        None
    };
    let events = match filtered {
        Some(filtered) => ColdReadEvents::Filtered(filtered),
        None if include_events => ColdReadEvents::Slice(slice),
        None => ColdReadEvents::Slice(&[]),
    };
    // Serialize the balanced log slice in one pass (borrowed typed events).
    // The legacy `{id}` request keeps its exact reply shape (no `total` or
    // revision).
    let reply = ColdReadReply {
        log: ColdReadLog {
            header: &loaded.meta,
            inherited_event_count: loaded.inherited_event_count,
            events,
            total: paged.then_some(total),
            revision: paged.then_some(revision),
        },
    };
    serde_json::to_vec(&reply).map_err(|error| format!("cold read reply encode failed: {error}"))
}

/// The event list of a cold-read reply: a direct borrowed slice for an
/// unfiltered read or a borrowed reference list after the `types` filter.
#[derive(serde::Serialize)]
#[serde(untagged)]
pub(super) enum ColdReadEvents<'a> {
    Slice(&'a [SessionEvent]),
    Filtered(Vec<&'a SessionEvent>),
}

/// The wire reply of one balanced cold log (dsh `readColdSessionLog`).
#[derive(serde::Serialize)]
pub(super) struct ColdReadReply<'a> {
    pub(super) log: ColdReadLog<'a>,
}

/// The `log` object of a cold-read reply.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ColdReadLog<'a> {
    pub(super) header: &'a SessionHeader,
    pub(super) inherited_event_count: u64,
    pub(super) events: ColdReadEvents<'a>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) total: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) revision: Option<String>,
}

/// Serves one stored session's latest `request/header` snapshot (the M3
/// ACP resume route preference): the cold log folds to its last header,
/// and an absent session answers the empty object (the cold-read
/// absence shape).
pub(super) fn service_persisted_request_header(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let header = service
        .provider()
        .request_header(&id)
        .map_err(persisted_cold_read_text)?;
    if header.is_none()
        && service
            .provider()
            .stat(&id)
            .map_err(persisted_cold_read_text)?
            .is_none()
    {
        return reply_bytes(&serde_json::json!({}), "persisted request-header absence");
    }
    reply_bytes(
        &serde_json::json!({ "header": header }),
        "persisted request-header",
    )
}

/// Renders one cold-read failure the wire face carries (the
/// corruption-classified prefix; the dsh error-name check's wire form).
pub(super) fn persisted_cold_read_text(error: PersistError) -> String {
    match error {
        PersistError::Corruption(message) => {
            format!("SessionPersistenceCorruptionError: {message}")
        }
        other => other.to_string(),
    }
}

/// Serves one stored session's log as canonical JSONL text (the dsh
/// `serializeSessionLog` / `readSessionLogText` pair): the physical header
/// line rebuilt by the writer's own rules plus one line per committed
/// event. An absent session answers the empty object.
///
/// # Errors
///
/// Returns the persistence refusal (with the corruption prefix) or the
/// export encode failure text.
pub(super) fn service_persisted_export_text(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let Some(text) = service
        .provider()
        .export_text(&id)
        .map_err(persisted_cold_read_text)?
    else {
        return reply_bytes(&serde_json::json!({}), "persisted export absence");
    };
    reply_bytes(&serde_json::json!({ "text": text }), "persisted export")
}

/// Serves one cold append to a STORED session (the messageFeedback
/// cold-write arm; the dsh `persistence.open(id, 'write')` → read /
/// append / flush / close pair folded into one require).
///
/// The write goes through the backend's single-writer lease, so a live
/// session's own write claim refuses exactly as a concurrent
/// `open('write')` would — the cold arm can never interleave a live
/// driver's appends. The event is log-only (no surface metadata), its
/// sequence continues the stored log's logical length, and the type
/// must already sit in the read-path vocabulary (an undeclared type
/// fails the wire decode before any append happens).
///
/// # Errors
///
/// Returns the persistence refusal family (`NotFound` for an unknown
/// id, `AlreadyOwned` for a taken write claim) or the decode/encode
/// refusal texts.
pub(super) fn service_persisted_cold_append(
    service: &SessionService,
    request: &serde_json::Value,
) -> Result<Vec<u8>, String> {
    let id = require_id(request, "id")?;
    let type_name = require_str(request, "type")?;
    let data_value = request
        .get("data")
        .cloned()
        .ok_or_else(|| "session service payload requires data".to_owned())?;
    let seq = service
        .provider()
        .cold_append(&id, &type_name, data_value)?;
    reply_bytes(&serde_json::json!({ "seq": seq }), "cold append")
}

/// Serves one dynamic-channel invocation against the assembled runtime: a
/// pure (JSON-in, JSON-out) function so the face stays testable.
///
/// # Errors
///
/// Returns the failure text the host surfaces as `STATUS_FAILED`: payload
/// decode refusals, the owning store/persistence check verbatim, or the
/// unknown-method text.
pub fn dispatch(
    method: u32,
    payload: &[u8],
    service: &mut SessionService,
) -> Result<Vec<u8>, String> {
    if method == METHOD_SESSION_APPEND {
        return service_append_wire(service, payload);
    }
    let request: serde_json::Value = serde_json::from_slice(payload)
        .map_err(|error| format!("session service payload must be JSON: {error}"))?;
    // Every arm returns already-encoded wire bytes: the hot reads serialize
    // borrowed typed data in one pass instead of building a `Value` tree the
    // dispatcher would walk again (bug.md R3 — the double traversal was a
    // measured per-step cost on long sessions).
    match method {
        METHOD_SESSION_CREATE => service_create(service, &request),
        METHOD_SESSION_APPEND => service_append_value(service, &request),
        METHOD_SESSION_FLUSH => service_flush(service, &request),
        METHOD_SESSION_FORK => service_fork(service, &request),
        METHOD_SESSION_FORK_SEED => service_fork_seed(service, &request),
        METHOD_SESSION_RESUME => service_resume(service, &request),
        METHOD_SESSION_RESTORE => service_restore(service, &request),
        METHOD_SESSION_DISPOSE => service_dispose(service, &request),
        METHOD_SESSION_DRAIN => service_drain(service, &request),
        METHOD_SESSION_READ => service_read(service, &request),
        METHOD_REQUEST_HEADER => service_request_header(service, &request),
        METHOD_TOOL_HISTORY => service_tool_history(service, &request),
        METHOD_SURFACE_GENERATION => service_surface_generation(service, &request),
        METHOD_DERIVE_MESSAGES => service_derive_messages(service, &request),
        METHOD_REQUEST_CONTEXT => service_request_context(service, &request),
        METHOD_SYSTEM_NODES => service_system_nodes(service, &request),
        METHOD_PERSISTED_LIST => service_persisted_list(service),
        METHOD_PERSISTED_STAT => service_persisted_stat(service, &request),
        METHOD_PERSISTED_IDENTITY => service_persisted_identity(service),
        METHOD_PERSISTED_DELETE => service_persisted_delete(service, &request),
        METHOD_PERSISTED_CAPABILITIES => service_persisted_capabilities(service),
        METHOD_PERSISTED_RESERVE_DELETION => service_persisted_reserve_deletion(service, &request),
        METHOD_PERSISTED_RESERVATION_DELETE => {
            service_persisted_reservation_delete(service, &request)
        }
        METHOD_PERSISTED_RESERVATION_RELEASE => {
            service_persisted_reservation_release(service, &request)
        }
        METHOD_PERSISTED_COLD_READ => service_persisted_cold_read(service, &request),
        METHOD_PERSISTED_COLD_APPEND => service_persisted_cold_append(service, &request),
        METHOD_PERSISTED_REQUEST_HEADER => service_persisted_request_header(service, &request),
        METHOD_PERSISTED_EXPORT_TEXT => service_persisted_export_text(service, &request),
        _ => Err(format!("unknown session-persistence method {method}")),
    }
}
