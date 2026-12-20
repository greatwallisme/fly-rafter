use super::{SessionService, optional_bool, optional_id, optional_str, optional_u64, require_str};
use crate::persist::PersistError;
use crate::store::ListenerError;
use crate::store::SessionMeta;
use fr_wire::event::SessionEvent;
use fr_wire::event::SurfaceOp;

/// One metadata observer's projected event: the identity fields plus the
/// requested `data` keys (empty allowlist keeps `{}` and never touches the
/// event body). Used by `SESSION_READ`'s optional `dataFields` projection.
pub(super) fn projected_read_event(
    event: &SessionEvent,
    fields: &std::collections::BTreeMap<String, Vec<String>>,
) -> serde_json::Value {
    let kind = event.event_type();
    let Some(allowed) = fields.get(kind) else {
        return serde_json::to_value(event).unwrap_or(serde_json::Value::Null);
    };
    let mut projected = serde_json::Map::new();
    projected.insert(
        "type".to_owned(),
        serde_json::Value::String(kind.to_owned()),
    );
    projected.insert("seq".to_owned(), serde_json::Value::from(event.seq.get()));
    projected.insert("time".to_owned(), serde_json::Value::from(event.time));
    let data = if allowed.is_empty() {
        serde_json::Map::new()
    } else {
        serde_json::to_value(event)
            .ok()
            .and_then(|value| {
                value
                    .get("data")
                    .and_then(serde_json::Value::as_object)
                    .cloned()
            })
            .map(|data| {
                data.into_iter()
                    .filter(|(field, _)| allowed.iter().any(|allowed| allowed == field))
                    .collect()
            })
            .unwrap_or_default()
    };
    projected.insert("data".to_owned(), serde_json::Value::Object(data));
    serde_json::Value::Object(projected)
}

/// Decodes the shared `meta` object; absent fields keep their defaults, and
/// wrong-typed fields are refused (the same fail-closed decode the numeric
/// and origin fields already apply).
pub(super) fn decode_meta(request: &serde_json::Value) -> Result<SessionMeta, String> {
    let Some(meta) = request.get("meta") else {
        return Ok(SessionMeta::default());
    };
    let origin = match meta.get("origin") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => Some(
            serde_json::from_value::<fr_wire::event::Origin>(value.clone())
                .map_err(|error| format!("meta.origin must be a wire origin: {error}"))?,
        ),
    };
    Ok(SessionMeta {
        created_at: match meta.get("createdAt") {
            None | Some(serde_json::Value::Null) => None,
            Some(value) => Some(
                value
                    .as_i64()
                    .ok_or_else(|| "meta.createdAt must be an integer".to_owned())?,
            ),
        },
        cwd: optional_str(meta, "cwd")?,
        parent_session: optional_id(meta, "parentSession")?,
        is_seeded: optional_bool(meta, "isSeeded")?.unwrap_or(false),
        origin,
        delegation_depth: optional_u64(meta, "delegationDepth")?,
        agent_preset: optional_str(meta, "agentPreset")?,
    })
}

pub(super) fn decode_seed(request: &serde_json::Value) -> Result<Vec<SessionEvent>, String> {
    match request.get("seed") {
        None | Some(serde_json::Value::Null) => Ok(Vec::new()),
        Some(value) => serde_json::from_value::<Vec<SessionEvent>>(value.clone())
            .map_err(|error| format!("seed events must be wire event envelopes: {error}")),
    }
}

/// Decodes one `session.append` request's raw fields: the dsh
/// `append(type, data, opts?)` contract over the wire. Routing between the
/// plugin-record path and the typed path stays with the caller.
pub(super) fn decode_append(request: &serde_json::Value) -> Result<AppendParts, String> {
    let type_name = require_str(request, "type")?;
    let data_value = request
        .get("data")
        .cloned()
        .ok_or_else(|| "session service payload requires data".to_owned())?;
    let surface_op = match request.get("surfaceOp") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => Some(
            serde_json::from_value::<SurfaceOp>(value.clone())
                .map_err(|error| format!("surfaceOp must be a wire surface op: {error}"))?,
        ),
    };
    let source_event_seqs = match request.get("sourceEventSeqs") {
        None | Some(serde_json::Value::Null) => None,
        Some(value) => Some(
            serde_json::from_value::<Vec<fr_wire::ids::SessionSeq>>(value.clone()).map_err(
                |error| {
                    let detail = error.to_string();
                    if detail.contains("safe integer") {
                        // A member outside the dsh safe-integer domain: a
                        // range violation, not a shape violation. The
                        // exact value travels inside the SessionSeq
                        // refusal text.
                        format!("sourceEventSeqs {detail}")
                    } else {
                        format!("sourceEventSeqs must be a seq array: {error}")
                    }
                },
            )?,
        ),
    };
    Ok((type_name, data_value, surface_op, source_event_seqs))
}

/// One decoded `session.append` request: type key, raw data object, and
/// the optional surface metadata.
pub(super) type AppendParts = (
    String,
    serde_json::Value,
    Option<SurfaceOp>,
    Option<Vec<fr_wire::ids::SessionSeq>>,
);

pub(super) fn persistence_text(error: &PersistError) -> ListenerError {
    error.to_string()
}

impl SessionService {
    /// Declares plugin-owned durable event types into the shared read-path
    /// vocabulary (the wire `declare-event-types` arm's landing; the read
    /// gate consumes the same handle).
    ///
    /// # Errors
    ///
    /// Returns the vocabulary refusal for a duplicate declaration.
    pub fn declare_types(&self, types: &[String]) -> Result<(), String> {
        self.backend
            .declare_types(types)
            .map_err(|error| error.to_string())
    }
    /// Whether the read-path vocabulary knows one event type: the cold
    /// append's admission check (an undeclared durable type must never
    /// enter a log, because the read gate would refuse it back).
    ///
    /// # Errors
    ///
    /// Returns the read gate's refusal wording for an unknown type.
    pub fn refuse_undeclared_type(&self, type_name: &str) -> Result<(), String> {
        if self.backend.knows_type(type_name) {
            return Ok(());
        }
        Err(format!(
            "format v4 contains unknown event type {}",
            serde_json::to_string(type_name).unwrap_or_default()
        ))
    }
    /// Idempotent activation-time declare (the wire `ensure` arm's
    /// landing): known types are skipped, the unknown subset lands with
    /// the strict declare's admission. The re-activation channel for
    /// activations that share one process-wide vocabulary.
    ///
    /// # Errors
    ///
    /// Returns the vocabulary refusal for an unknown-subset collision
    /// (unreachable through the `ensure` filtering).
    pub fn ensure_event_types(&self, types: &[String]) -> Result<(), String> {
        self.backend
            .ensure_event_types(types)
            .map_err(|error| error.to_string())
    }
}
