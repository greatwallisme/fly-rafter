// Rust guideline compliant 2026-11-23
//! The `session` RPC namespace (appendix v3 §8.1; dsh
//! `api/session-controller/src/index.ts` and its sub-controllers).
//!
//! Nineteen unary adapters compose the existing fr domain services over the
//! [`Services`] seam: reads (`list`/`search`/`page`/`projections`/
//! `modelCatalog`), writes (`create`/`rename`/`fork`/`prompt`/`cancel`/
//! `updateQueue`), model selection (`selectModel`/`initializeDefaultModel`),
//! and the workspace-desktop probes (fr has no native opener, so
//! `canOpenWorkspacePath` answers false and `workspacePathApplications` an
//! empty list — the dsh "no native handler" arm, never a fabricated value).
//!
//! A domain failure answers the dsh error code with its details
//! (`session/not-found`, `gateway/bad-request`, …); an unreachable composed
//! service is `gateway/internal`. The fr session-search engine mounts with the
//! search-disabled terminal state, so `search` answers the dsh
//! "no provider mounted" text rather than fabricating hits.

use std::io::Write;

use serde_json::{Value, json};

use fr_wire::services::{
    agent, agent_default_model, agent_presets as agent_presets_wire, attachments, llm,
    session_persistence, session_projections, session_query, session_title, workspace,
};
use fr_wire::web_rpc::{RpcError, RpcResult};

use crate::services::Services;

/// The `session-projection-cache` service face (owner crate
/// `fr-session-projection-cache`; the store has no `fr-wire` face module yet,
/// so the owner-side constants are mirrored here and pinned by the session
/// tests against the live reply shapes).
mod projection_cache {
    /// The provided service name.
    pub const SERVICE_NAME: &str = "session-projection-cache";
    /// The zero-I/O listing read (`{header, keys?}` → `{snapshot}`).
    pub const METHOD_CACHED_SNAPSHOT: u32 = 0;
}

/// The dsh session-search query cap in UTF-16 code units.
const SEARCH_QUERY_MAX_CHARS: usize = 500;

/// The ancestor-walk bound for `forkWorkspace` (the subagent recursion limit:
/// a lineage deeper than this is not a fork target chain).
const MAX_ANCESTOR_WALK: usize = 8;

/// One decoded RPC call: the endpoint's arguments plus the correlation id.
#[derive(Debug, Clone, Copy)]
pub struct Call<'a> {
    /// The `namespace/method` endpoint.
    pub endpoint: &'a str,
    /// The validated named arguments.
    pub args: &'a Value,
}

/// Dispatches one `session/*` method to its adapter, answering `Some(_)` when
/// this namespace owns the endpoint and `None` when it does not.
pub fn dispatch(
    services: &dyn Services,
    receipts: Option<&crate::upload::Receipts>,
    call: Call<'_>,
) -> Option<RpcResult> {
    let (namespace, method) = fr_wire::web_rpc::parse_endpoint(call.endpoint)?;
    if namespace != "session" {
        return None;
    }
    Some(match method {
        "list" => list(services),
        "search" => search(call.args),
        "page" => page(services, call.args),
        "projections" => projections(services, call.args),
        "modelCatalog" => model_catalog(services),
        "create" => create(services, call.args),
        "rename" => rename(services, call.args),
        "fork" => fork(services, call.args),
        "prompt" => prompt(services, receipts, call.args),
        "cancel" => cancel(services, call.args),
        "updateQueue" => update_queue(services, call.args),
        "selectModel" => select_model(services, call.args),
        "initializeDefaultModel" => initialize_default_model(services),
        "canOpenWorkspacePath" => RpcResult::value(json!(false)),
        "workspacePathApplications" => RpcResult::value(json!([])),
        "openWorkspacePath" => open_workspace_path(call.args),
        "attachment" => attachment(services, call.args),
        // A stream endpoint is opened through `webApi#stream-open`, never the
        // unary seat; the gateway answers `gateway/signature-invalid` before it
        // gets here, so these arms are a truthful backstop.
        "follow" | "control" => RpcResult::failure(RpcError::at_endpoint(
            fr_wire::web_rpc::CODE_SIGNATURE_INVALID,
            call.endpoint,
            "stream methods must be opened through the stream carrier",
        )),
        other => RpcResult::failure(RpcError::at_endpoint(
            fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
            call.endpoint,
            format!("session method {other:?} is not exported by this build"),
        )),
    })
}

/// A domain failure as a `RpcResult` with the code, message, and details.
pub(crate) fn failure(code: &str, message: impl Into<String>, details: Value) -> RpcResult {
    RpcResult::failure(RpcError::new(code, message, details))
}

/// A `gateway/bad-request` failure with an empty details map.
pub(crate) fn bad_request(message: impl Into<String>) -> RpcResult {
    failure(
        fr_wire::web_rpc::CODE_BAD_REQUEST,
        message,
        Value::Object(serde_json::Map::new()),
    )
}

/// A `gateway/internal` failure with empty details.
fn internal(message: impl Into<String>) -> RpcResult {
    failure(
        fr_wire::web_rpc::CODE_INTERNAL,
        message,
        Value::Object(serde_json::Map::new()),
    )
}

/// One argument as a non-empty string, or a `gateway/bad-request`.
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn require_string(args: &Value, field: &str) -> Result<String, RpcResult> {
    match args.get(field).and_then(Value::as_str) {
        Some(value) if !value.is_empty() => Ok(value.to_owned()),
        Some(_) => Err(bad_request(format!("{field} must not be empty"))),
        None => Err(bad_request(format!("{field} is required"))),
    }
}

// ---- reads -----------------------------------------------------------

/// Reads the visible stored-session rows (the dsh `ApiSessionList.list`).
///
/// Every persisted session is listed, subagent children included: dsh's
/// `list` never filters by origin (only sessions without a `cwd` are
/// skipped), and the browser hides child rows itself
/// (`sessionVisible: session.origin === 'subagent' -> false`). The child
/// rows are what lets the sidebar resolve a child's parent title and what
/// makes a child selectable as a read-only addressed conversation.
fn list(services: &dyn Services) -> RpcResult {
    let Ok(listing) = services.call(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        &json!({}),
    ) else {
        return internal("session listing failed: the session-persistence read is unavailable");
    };
    let rows = listing
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    // The liveness of every listed session in one round trip (the dsh
    // `ctx.sessions.get(...)` probe): `agentAvailable` is a live fact, and
    // `running` is only meaningful for a live one.
    let candidate_ids: Vec<&str> = rows
        .iter()
        .filter_map(|row| row.get("header"))
        .filter(|header| header.get("cwd").is_some_and(|cwd| !cwd.is_null()))
        .filter_map(|header| header.get("id").and_then(Value::as_str))
        .collect();
    let live = services
        .call(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE_SET,
            &json!({ "sessionIds": candidate_ids }),
        )
        .ok()
        .and_then(|reply| reply.get("live").cloned())
        .unwrap_or_else(|| json!({}));
    let mut items: Vec<Value> = Vec::with_capacity(rows.len());
    for row in rows {
        let Some(header) = row.get("header") else {
            continue;
        };
        let Some(session_id) = header.get("id").and_then(Value::as_str) else {
            continue;
        };
        // dsh `list` skips a record without a cwd: such a row has no
        // display title and no workspace to attach to.
        if header.get("cwd").is_none_or(Value::is_null) {
            continue;
        }
        let updated_at = header
            .get("createdAt")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        let available = live
            .get(session_id)
            .and_then(Value::as_bool)
            .unwrap_or(false);
        // The title source follows the dsh listing split (list.ts):
        // `projectionsFor(header, session)` reads a LIVE session's title from
        // the live title service (its just-committed fold, which the persisted
        // cache lags), and a STORED session's title from the persisted
        // projection cache by header alone (zero I/O; never a log decode).
        // Reading the live service for a stored row would fold its whole log —
        // the historical-log load stall.
        let title = if available {
            session_title_of(services, session_id)
        } else {
            session_title_hint(services, header)
        };
        items.push(session_summary(
            header,
            session_id,
            updated_at,
            available,
            available && session_running(services, session_id),
            title,
        ));
    }
    items.sort_by(|left, right| {
        let left_at = left
            .get("updatedAt")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        let right_at = right
            .get("updatedAt")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        right_at.cmp(&left_at)
    });
    RpcResult::value(json!({ "items": items }))
}

/// Whether one LIVE session's loop reports `Running` (the dsh
/// `agents.get(id)?.status === 'running'`). Only asked for a session the
/// batch liveness read already proved live: `METHOD_STATUS` builds a mailbox,
/// which must never happen for a cold session.
fn session_running(services: &dyn Services, session_id: &str) -> bool {
    services
        .call(
            agent::SERVICE_NAME,
            agent::METHOD_STATUS,
            &json!({ "sessionId": session_id }),
        )
        .ok()
        .and_then(|reply| {
            reply
                .get("status")
                .and_then(Value::as_str)
                .map(|s| s == "running")
        })
        .unwrap_or(false)
}

/// One `SessionSummary` row (the dsh `summarizeCold` projection, plus the
/// live facts the dsh `summaryFor` arm carries).
fn session_summary(
    header: &Value,
    session_id: &str,
    updated_at: i64,
    agent_available: bool,
    running: bool,
    title: Option<String>,
) -> Value {
    let mut summary = serde_json::Map::new();
    summary.insert("sessionId".to_owned(), json!(session_id));
    summary.insert("updatedAt".to_owned(), json!(updated_at));
    summary.insert("agentAvailable".to_owned(), json!(agent_available));
    summary.insert("running".to_owned(), json!(running));
    summary.insert("blank".to_owned(), json!(false));
    // The durable `session/title` fold (the dsh `summarizeCold` title field):
    // a session that has folded no title yet omits the field so the client's
    // `displayTitleOf` chain falls back to the cwd basename, then the id —
    // never a fabricated title.
    if let Some(title) = title {
        summary.insert("title".to_owned(), json!(title));
    }
    for (wire, key) in [
        ("parentSessionId", "parentSession"),
        ("origin", "origin"),
        ("cwd", "cwd"),
    ] {
        if let Some(value) = header.get(key).filter(|value| !value.is_null()) {
            summary.insert(wire.to_owned(), value.clone());
        }
    }
    Value::Object(summary)
}

/// Reads one session's folded title through the title service (the dsh
/// `sessionTitle.get`; the `session/title` log fold). A session that has
/// folded no title yet answers `None`.
///
/// The read is best-effort for the listing: a title-service refusal never
/// fails the whole list — the row simply carries no title and the client
/// falls back through `displayTitleOf`. This mirrors the dsh listing, where
/// a session without a folded title renders the cwd basename.
fn session_title_of(services: &dyn Services, session_id: &str) -> Option<String> {
    let reply = services
        .call(
            session_title::SERVICE_NAME,
            session_title::METHOD_GET,
            &json!({ "id": session_id }),
        )
        .ok()?;
    reply
        .get("snapshot")
        .and_then(|snapshot| snapshot.get("title"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Reads one stored session's title from the persisted projection cache by
/// header alone — the dsh `list.ts::summarizeCold` /
/// `sessionProjectionCache.cachedPredecessorTitle(header)` arm.
///
/// Zero I/O (an in-memory storage-domain read) and never a log decode. A
/// cache miss answers `None`, and the client falls through `displayTitleOf`
/// to the cwd basename. This is the listing's correct title source for a
/// STORED row: the live title service would fold that row's whole log, turning
/// a listing of N stored sessions into N full-log cold reads (the
/// historical-log load stall).
///
/// A cache READ failure (unreachable service, malformed header) still leaves
/// the row titleless — never a failure of the whole listing — but it leaves a
/// diagnostic trace (the dsh `projectionsFor` warn-and-serve-without-it arm),
/// so a failing cache is visible instead of silently blanking every title.
fn session_title_hint(services: &dyn Services, header: &Value) -> Option<String> {
    let reply = match services.call(
        projection_cache::SERVICE_NAME,
        projection_cache::METHOD_CACHED_SNAPSHOT,
        &json!({ "header": header, "keys": ["title"] }),
    ) {
        Ok(reply) => reply,
        Err(error) => {
            let session_id = header.get("id").and_then(Value::as_str).unwrap_or_default();
            eprintln!(
                "fr-web-api: session list: the projection cache title read for \"{session_id}\" \
failed; serving the row without it: {error}"
            );
            return None;
        }
    };
    reply
        .get("snapshot")
        .and_then(|snapshot| snapshot.get("values"))
        .and_then(|values| values.get("title"))
        .and_then(Value::as_str)
        .map(str::to_owned)
}
///
/// The fr `session-query` engine mounts with the search-disabled terminal
/// state (`SESSION_QUERY_SEARCH_DISABLED`); the dsh "provider absent" branch
/// answers `gateway/internal`, which this adapter preserves rather than
/// fabricating hits.
fn search(args: &Value) -> RpcResult {
    let query = args
        .get("query")
        .and_then(Value::as_str)
        .map(str::trim)
        .unwrap_or_default();
    if query.is_empty() {
        return bad_request("session search query must not be empty");
    }
    if query.chars().count() > SEARCH_QUERY_MAX_CHARS {
        return bad_request(format!(
            "session search query must contain at most {SEARCH_QUERY_MAX_CHARS} UTF-16 code units"
        ));
    }
    if query.contains('\0') {
        return bad_request("session search query must not contain NUL");
    }
    internal("session search is unavailable: this deployment does not mount a search backend")
}

/// Reads one message-aligned backwards history page (the dsh
/// `SessionHistoryController.page`).
fn page(services: &dyn Services, args: &Value) -> RpcResult {
    let Some(session_id) = session_id_of_address(args.get("address")) else {
        return bad_request("address must carry sessionId or childSessionId");
    };
    let through_seq = args.get("throughSeq").and_then(Value::as_i64);
    let before_seq = args.get("beforeSeq").and_then(Value::as_i64);
    let max_messages = args.get("maxMessages").and_then(Value::as_u64);
    if through_seq.is_some_and(|through| through < -1) {
        return bad_request("throughSeq must be an integer greater than or equal to -1");
    }
    if before_seq.is_some_and(|before| before < 0) {
        return bad_request("beforeSeq must be a non-negative safe integer");
    }
    if max_messages == Some(0) {
        return bad_request("maxMessages must be a positive safe integer");
    }
    if let Err(failure) = validate_history_window(args) {
        return failure;
    }
    let log = match read_log(services, &session_id) {
        Ok(Some(log)) => log,
        Ok(None) => return session_not_found(&session_id),
        Err(error) => return internal(format!("session page read failed: {error}")),
    };
    // The address gate is shared with `follow` (dsh `page` -> `sourceFor` ->
    // `validateAddress`): a plain address on a child is `session/agent-busy`,
    // and a subagent address must belong to the named parent with a matching
    // mode. Without this, the two read faces would disagree about who may
    // read a child.
    let header = log.get("header").cloned().unwrap_or(Value::Null);
    if let Err(failure) = validate_address(
        services,
        args.get("address"),
        &header,
        log.get("inheritedEventCount")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        &session_id,
    ) {
        return failure;
    }
    let events = log
        .get("events")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let cursor = events
        .iter()
        .filter_map(|event| event.get("seq").and_then(Value::as_u64))
        .max()
        .map_or(-1_i64, |seq| i64::try_from(seq).unwrap_or(-1));
    let through = through_seq.unwrap_or(-1);
    if through > cursor {
        return bad_request(format!(
            "session page through seq {through} is past cursor {cursor}"
        ));
    }
    // dsh `SessionLogOffset(Math.min(throughSeq + 1, ...))`: `throughSeq=-1`
    // is the empty-prefix cut (`end=0`), so the page carries no record.
    let ceiling = usize::try_from(through.saturating_add(1).max(0)).unwrap_or(0);
    let end = before_seq.map_or(ceiling, |before| {
        usize::try_from(before.max(0))
            .unwrap_or(usize::MAX)
            .min(ceiling)
    });
    let max_messages = usize::try_from(max_messages.unwrap_or(50)).unwrap_or(50);
    let (records, has_more) = paginate(&events, end, max_messages, TurnWindow::from_args(args));
    RpcResult::value(json!({
        "records": records,
        "hasMore": has_more,
    }))
}

/// The decoded `turnWindow` request (dsh `SessionPageRequest['turnWindow']`).
#[derive(Debug, Clone, Copy)]
struct TurnWindow {
    min_messages: usize,
    min_turns: usize,
}

impl TurnWindow {
    /// Decodes the window from the request args (`None` when absent).
    fn from_args(args: &Value) -> Option<Self> {
        let window = args.get("turnWindow").filter(|value| value.is_object())?;
        Some(Self {
            min_messages: usize::try_from(window.get("minMessages").and_then(Value::as_u64)?)
                .ok()?,
            min_turns: usize::try_from(window.get("minTurns").and_then(Value::as_u64)?).ok()?,
        })
    }
}

/// One paginated slice (the dsh `paginate`): the records plus whether an
/// earlier cut exists.
///
/// The walk runs backwards over the `end` prefix, stopping at a `turn/start`
/// once both window minima are met (`turnWindow`) or after `max_messages`
/// append-origin messages, cutting to the group start (the lowest
/// `sourceEventSeqs` entry) so a projected message keeps its sources.
fn paginate(
    events: &[Value],
    end: usize,
    max_messages: usize,
    turn_window: Option<TurnWindow>,
) -> (Vec<Value>, bool) {
    let end = end.min(events.len());
    let max_messages = max_messages.max(1);
    let mut count = 0_usize;
    let mut turns = 0_usize;
    let mut cut = 0_usize;
    for index in (0..end).rev() {
        let event = &events[index];
        let kind = event
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        if let Some(window) = turn_window
            && kind == "turn/start"
        {
            turns += 1;
            if count >= window.min_messages && turns >= window.min_turns {
                cut = index;
                break;
            }
        }
        if !matches!(kind, "user/message" | "assistant/message") {
            continue;
        }
        if let Some(op) = event.get("surfaceOp")
            && op.as_str() != Some("append")
        {
            continue;
        }
        count += 1;
        if count >= max_messages {
            cut = group_start(&events[index], index);
            break;
        }
    }
    let records: Vec<Value> = events[cut..end]
        .iter()
        .map(|event| json!({ "type": "event", "event": event }))
        .collect();
    (records, cut > 0)
}

/// The lowest index a message's `sourceEventSeqs` reaches (never above the
/// message itself): the cut keeps a projected message's sources in the slice.
fn group_start(event: &Value, index: usize) -> usize {
    let mut start = index;
    if let Some(sources) = event.get("sourceEventSeqs").and_then(Value::as_array) {
        for source in sources.iter().filter_map(Value::as_u64) {
            if let Ok(source) = usize::try_from(source)
                && source < start
            {
                start = source;
            }
        }
    }
    start
}

/// Reads one session's exact projections (the dsh `projections` arm): a live
/// checkpoint block, the stored cache block, or `session/projections-unavailable`.
fn projections(services: &dyn Services, args: &Value) -> RpcResult {
    let session_id = match require_string(args, "sessionId") {
        Ok(id) => id,
        Err(error) => return error,
    };
    // Live: the projection registry's checkpoint for the live session.
    if let Ok(reply) = services.call(
        session_projections::SERVICE_NAME,
        session_projections::METHOD_CHECKPOINT,
        &json!({ "id": session_id }),
    ) && let Some((values, as_of)) = view_rows(services, reply.get("rows"))
    {
        return RpcResult::value(json!({
            "kind": "sequenced",
            "asOfSeq": as_of,
            "values": values,
        }));
    }
    // Stored: the persisted header + the projection cache's cached block.
    let header = match stored_header(services, &session_id) {
        Ok(Some(header)) => header,
        Ok(None) => return RpcResult::value(Value::Null),
        Err(error) => return internal(format!("session projection header read failed: {error}")),
    };
    if let Ok(reply) = services.call(
        projection_cache::SERVICE_NAME,
        projection_cache::METHOD_CACHED_SNAPSHOT,
        &json!({ "header": header }),
    ) && let Some(snapshot) = reply.get("snapshot").filter(|value| !value.is_null())
    {
        let as_of = snapshot
            .get("asOfSeq")
            .and_then(Value::as_i64)
            .unwrap_or_default();
        let values = snapshot.get("values").cloned().unwrap_or_else(|| json!({}));
        return RpcResult::value(json!({
            "kind": "sequenced",
            "asOfSeq": as_of,
            "values": values,
        }));
    }
    failure(
        "session/projections-unavailable",
        "Session projections are unavailable",
        Value::Object(serde_json::Map::new()),
    )
}

/// Runs the projection registry's `view` over stored rows and returns the
/// `(values, asOfSeq)` pair when non-empty.
///
/// The registry's `view` face already serves each unit's WIRE value: the
/// registrant's own view endpoint executes on the owner side (the dsh
/// `viewCell`), so nothing here may crop again — a second crop would
/// re-derive `plan` from an already-cropped `{active, pending}` and answer
/// `pending: false` for every value.
fn view_rows(services: &dyn Services, rows: Option<&Value>) -> Option<(Value, i64)> {
    let rows = rows.filter(|value| value.is_object())?;
    let reply = services
        .call(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_VIEW,
            &json!({ "rows": rows }),
        )
        .ok()?;
    let values = reply.get("values").filter(|value| value.is_object())?;
    if values.as_object().is_some_and(serde_json::Map::is_empty) {
        return None;
    }
    let as_of = reply
        .get("asOfSeq")
        .and_then(Value::as_i64)
        .unwrap_or_default();
    Some((values.clone(), as_of))
}

/// Builds the browser model catalog (the dsh `buildModelCatalog`).
fn model_catalog(services: &dyn Services) -> RpcResult {
    let providers = services
        .call(llm::SERVICE_NAME, llm::METHOD_LIST_PROVIDERS, &json!({}))
        .unwrap_or_else(|_error| json!({ "providers": [] }));
    let mut groups: Vec<Value> = Vec::new();
    let mut failures: Vec<Value> = Vec::new();
    let provider_rows = providers
        .get("providers")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for provider in provider_rows {
        let Some(id) = provider.get("id").and_then(Value::as_str) else {
            continue;
        };
        let name = provider
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or(id)
            .to_owned();
        match services.call(
            llm::SERVICE_NAME,
            llm::METHOD_LIST_MODELS,
            &json!({ "provider": id }),
        ) {
            Ok(reply) => {
                let models = catalog_models(services, id, reply.get("models"));
                if models.is_empty() {
                    continue;
                }
                groups.push(json!({ "id": id, "name": name, "models": models }));
            }
            Err(error) => failures.push(json!({ "id": id, "name": name, "message": error })),
        }
    }
    let routable: Vec<&str> = groups
        .iter()
        .filter_map(|group| group.get("id").and_then(Value::as_str))
        .collect();
    RpcResult::value(json!({
        "default": Value::Null,
        "routableProviders": routable,
        "groups": groups,
        "failures": failures,
    }))
}

/// Maps one provider's model rows into catalog entries (reasoning efforts
/// come from the exact-route metadata).
fn catalog_models(services: &dyn Services, provider: &str, models: Option<&Value>) -> Vec<Value> {
    let Some(rows) = models.and_then(Value::as_array) else {
        return Vec::new();
    };
    rows.iter()
        .filter_map(|model| {
            let id = model.get("id").and_then(Value::as_str)?;
            let name = model.get("name").and_then(Value::as_str).unwrap_or(id);
            let mut entry = serde_json::Map::new();
            entry.insert("id".to_owned(), json!(id));
            entry.insert("name".to_owned(), json!(name));
            if let Some(description) = model.get("description").and_then(Value::as_str) {
                entry.insert("description".to_owned(), json!(description));
            }
            if let Ok(info) = services.call(
                llm::SERVICE_NAME,
                llm::METHOD_RESOLVE_MODEL_INFO,
                &json!({ "provider": provider, "model": id }),
            ) && let Some(reasoning) = info.get("reasoning").filter(|value| value.is_object())
            {
                entry.insert("reasoning".to_owned(), reasoning.clone());
            }
            Some(Value::Object(entry))
        })
        .collect()
}

// ---- writes ----------------------------------------------------------

/// Creates (or reuses) a session (the dsh `SessionCommandController.create`).
fn create(services: &dyn Services, args: &Value) -> RpcResult {
    if args.get("workspaceId").is_some() && args.get("cwd").is_some() {
        return bad_request("session.create accepts workspaceId or cwd, not both");
    }
    let workspace_id = args.get("workspaceId").and_then(Value::as_str);
    // The dsh `SessionCommandController.create` location arms
    // (`commands.ts:120-123`): a named workspace resolves to its path and
    // is the session's cwd; an unknown id refuses `workspace/not-found`
    // before anything is created.
    let cwd = match create_location(services, workspace_id, args) {
        Ok(cwd) => cwd,
        Err(refusal) => return *refusal,
    };
    let session_id = args
        .get("sessionId")
        .and_then(Value::as_str)
        .map_or_else(mint_session_id, str::to_owned);
    let requested_preset = args.get("agentPreset").and_then(Value::as_str);
    // The composeAgent chain (W3-b; the dsh agent.ts :387-401 resolve +
    // :276 conflict + :516-539 blank-reuse select): a named preset
    // resolves against the registry before anything else; a reuse
    // candidate rides the blank-reuse select arm.
    let mut resolved_preset: Option<String> = None;
    if let Some(requested) = requested_preset {
        match services.call(
            agent_presets_wire::SERVICE_NAME,
            agent_presets_wire::METHOD_READ_DOCUMENT,
            &json!({ "agentPreset": requested }),
        ) {
            // The registry's not-found/invalid refusals ride verbatim (the
            // adapter projects them); readDocument doubles as the resolve
            // face (the metadata read the resolve carries).
            Err(text) => return preset_refusal(&text),
            Ok(_) => resolved_preset = Some(requested.to_owned()),
        }
    } else {
        // The default arm (the dsh `composeAgent(undefined)` resolve:
        // `presets.resolve(undefined)` = the registry's defaultId, so a
        // session naming none still mounts a composition). See
        // [`resolve_default_preset`] for the arm's three outcomes.
        match resolve_default_preset(services) {
            Ok(Some(default_id)) => resolved_preset = Some(default_id),
            Ok(None) => {}
            Err(refusal) => return *refusal,
        }
    }
    // The reuse candidate's preset chain: a named session whose
    // turnBoundary shows a started turn refuses a named preset as
    // `agent-preset/conflict` (the dsh assertPresetApplicable); a blank
    // reuse whose projection differs selects through the registry
    // (locked → falls through to a minted session, the dsh reuseLive
    // arm).
    if requested_preset.is_some()
        && let Some(boundary) = projection_state_of(services, &session_id, "turnBoundary")
    {
        let started = boundary
            .get("openTurnStartSeq")
            .is_some_and(|open| !open.is_null())
            || boundary
                .get("lastTurn")
                .and_then(Value::as_u64)
                .unwrap_or(0)
                > 0;
        if started {
            return RpcResult::failure(RpcError::new(
                "agent-preset/conflict",
                format!(
                    "the deployment composes no agent preset roster, so session \"{session_id}\" cannot run preset \"{}\"",
                    resolved_preset.as_deref().unwrap_or_default()
                ),
                json!({
                    "sessionId": session_id,
                    "requestedPreset": resolved_preset,
                }),
            ));
        }
    }
    let mut request = json!({
        "sessionId": session_id,
        "cwd": cwd,
        "meta": { "cwd": cwd },
    });
    if let Some(preset) = &resolved_preset {
        request["meta"]["agentPreset"] = json!(preset);
    }
    // The route the created driver starts on (the dsh `agents.createSession`'s
    // `agentOptions: this.agentOptions()`, `session-controller/src/agent.ts`).
    // Without it the driver fails its first turn with its own
    // `has no provider/model` diagnostic, which is exactly the W6-f defect.
    let selection = default_selection(services);
    apply_default_route(&mut request, selection.as_ref());
    match services.call(agent::SERVICE_NAME, agent::METHOD_CREATE, &request) {
        Ok(reply) => {
            let created = reply
                .get("sessionId")
                .and_then(Value::as_str)
                .unwrap_or(&session_id)
                .to_owned();
            // The durable selection record (the dsh `agent.ts:537`
            // `agent.session.append('agent-preset/selected', …)` inside
            // `reuseSetup`, and the driver-side registry the projection
            // fold advances on): without it the `agentPreset` projection
            // stays null, the driver mount resolves nothing, and the
            // session runs plain native while its header line and this
            // reply both claim the preset (the 9g review's decisive
            // finding). The record is a declared plugin-owned type (the
            // `agent-preset/selected` durable append the select face
            // also writes); a session-persistence failure refuses the
            // create reply rather than answering a metadata lie.
            if let Some(preset) = &resolved_preset
                && services
                    .call(
                        session_persistence::SERVICE_NAME,
                        session_persistence::METHOD_SESSION_APPEND,
                        &json!({
                            "id": created,
                            "type": "agent-preset/selected",
                            "data": { "agentPreset": preset },
                        }),
                    )
                    .is_err()
            {
                return internal(
                    "failed to record the session preset selection: the session append failed",
                );
            }
            created_value(services, workspace_id, &created, resolved_preset.as_deref())
        }
        Err(error) => internal(format!("failed to create session: {error}")),
    }
}

/// The successful create reply, including the dsh attach arm (a named
/// workspace accounts the session right after the Agent exists,
/// `commands.ts:137-147`; a refused attach answers
/// `session/workspace-attach-failed` while the created session stays
/// published).
fn created_value(
    services: &dyn Services,
    workspace_id: Option<&str>,
    created: &str,
    preset: Option<&str>,
) -> RpcResult {
    if let Some(id) = workspace_id
        && let Err(error) = services.call(
            workspace::SERVICE_NAME,
            workspace::METHOD_ATTACH_SESSION,
            &json!({ "workspaceId": id, "sessionId": created }),
        )
    {
        return failure(
            "session/workspace-attach-failed",
            format!(
                "session \"{created}\" was created but could not attach to workspace \"{id}\": {error}"
            ),
            json!({ "sessionId": created, "workspaceId": id }),
        );
    }
    let mut value = serde_json::Map::new();
    value.insert("sessionId".to_owned(), json!(created));
    if let Some(preset) = preset {
        value.insert("agentPreset".to_owned(), json!(preset));
    }
    RpcResult::value(Value::Object(value))
}

/// The session's cwd for one create call (the dsh `commands.ts:120-123`
/// location arms): a named workspace's path, else the explicit cwd, else
/// the default directory.
///
/// # Errors
///
/// The workspace resolution refusing (`workspace/not-found` or the baseline
/// read failure).
fn create_location(
    services: &dyn Services,
    workspace_id: Option<&str>,
    args: &Value,
) -> Result<String, Box<RpcResult>> {
    if let Some(id) = workspace_id {
        return workspace_path_of(services, id);
    }
    Ok(args
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty())
        .map_or_else(default_cwd, str::to_owned))
}

/// Resolves one workspace id to its canonical path (the dsh
/// `workspaceRegistry.get(id)?.path`).
///
/// # Errors
///
/// The baseline read failing (`gateway/internal`), or the id naming no
/// workspace (`workspace/not-found`).
fn workspace_path_of(
    services: &dyn Services,
    workspace_id: &str,
) -> Result<String, Box<RpcResult>> {
    let baseline = services
        .call(
            workspace::SERVICE_NAME,
            workspace::METHOD_BASELINE,
            &json!({}),
        )
        .map_err(|error| {
            Box::new(internal(format!(
                "failed to resolve workspace \"{workspace_id}\": {error}"
            )))
        })?;
    let items = baseline
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    items
        .into_iter()
        .find(|item| item.get("workspaceId").and_then(Value::as_str) == Some(workspace_id))
        .and_then(|item| item.get("path").and_then(Value::as_str).map(str::to_owned))
        .ok_or_else(|| {
            Box::new(failure(
                "workspace/not-found",
                format!("workspace \"{workspace_id}\" not found"),
                json!({ "workspaceId": workspace_id }),
            ))
        })
}

/// The dsh `composeAgent(undefined)` default resolve; three outcomes:
///
/// - `Ok(Some(id))`: a roster default the declaration still carries
///   (the `readDocument` resolve face already validated it).
/// - `Ok(None)`: no default to compose — the empty roster (the dsh
///   `presets === undefined` arm) or an unreadable registry (the
///   transport-failure judgment: degrade to plain native with a stderr
///   line, never fabricate).
/// - `Err(refusal)`: the non-empty roster stamps no default (a
///   `selected-default` left the assembly), or the declared default
///   refuses `readDocument`. The dsh `resolve(undefined)` throws
///   not-found here; a silent plain-native downgrade would strip the
///   composition from every new session with no operator signal.
fn resolve_default_preset(services: &dyn Services) -> Result<Option<String>, Box<RpcResult>> {
    let reply = match services.call(
        agent_presets_wire::SERVICE_NAME,
        agent_presets_wire::METHOD_ROSTER,
        &json!({}),
    ) {
        Ok(reply) => reply,
        Err(error) => {
            eprintln!(
                "fr-web-api: session create: the preset roster read failed; composing plain native: {error}"
            );
            return Ok(None);
        }
    };
    let rows = reply
        .get("presets")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let default_id = rows
        .iter()
        .find(|row| row.get("isDefault").and_then(Value::as_bool) == Some(true))
        .and_then(|row| row.get("id"))
        .and_then(Value::as_str);
    match default_id {
        // The empty roster is the dsh `presets === undefined` arm (no
        // registry rows composed): plain native.
        None if rows.is_empty() => Ok(None),
        // A non-empty roster with no default stamp: the dsh resolve
        // throw (`agent-preset/not-found` with the declared ids as
        // `available`).
        None => {
            let available: Vec<&str> = rows
                .iter()
                .filter_map(|row| row.get("id").and_then(Value::as_str))
                .collect();
            Err(Box::new(RpcResult::failure(RpcError::new(
                "agent-preset/not-found",
                "the deployment composes no default agent preset",
                json!({ "available": available }),
            ))))
        }
        Some(default_id) => match services.call(
            agent_presets_wire::SERVICE_NAME,
            agent_presets_wire::METHOD_READ_DOCUMENT,
            &json!({ "agentPreset": default_id }),
        ) {
            Err(text) => Err(Box::new(preset_refusal(&text))),
            Ok(_) => Ok(Some(default_id.to_owned())),
        },
    }
}

/// Reads one projection state through the relay (the blank judgment's
/// data source; `None` when the relay is absent or the state is null).
fn projection_state_of(services: &dyn Services, session_id: &str, key: &str) -> Option<Value> {
    let payload = json!({ "id": session_id, "key": key });
    let reply = services
        .call(
            session_projections::SERVICE_NAME,
            session_projections::METHOD_STATE_OF,
            &payload,
        )
        .ok()?;
    match reply.get("state") {
        None | Some(Value::Null) => None,
        Some(state) => Some(state.clone()),
    }
}

/// Projects one registry refusal (the not-found/invalid documents ride
/// verbatim; a transport failure is `gateway/internal` — the settings
/// adapter's envelope-unwrapping judgment).
fn preset_refusal(text: &str) -> RpcResult {
    let mut candidate = serde_json::from_str::<Value>(text).ok();
    if let Some(document) = candidate.as_ref()
        && document.get("error").is_none()
        && let Some(message) = document.get("message").and_then(Value::as_str)
        && let Some(position) = message.find("failed: ")
    {
        candidate = serde_json::from_str(&message[position + "failed: ".len()..]).ok();
    }
    if let Some(error) = candidate
        .as_ref()
        .and_then(|document| document.get("error"))
    {
        return RpcResult::failure(RpcError::new(
            error
                .get("code")
                .and_then(Value::as_str)
                .unwrap_or(fr_wire::web_rpc::CODE_INTERNAL),
            error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("the preset registry refused"),
            error.get("details").cloned().unwrap_or_else(|| json!({})),
        ));
    }
    internal(format!("failed to resolve the agent preset: {text}"))
}

/// Renames one session through the title service (the dsh `rename`).
fn rename(services: &dyn Services, args: &Value) -> RpcResult {
    let session_id = match require_string(args, "sessionId") {
        Ok(id) => id,
        Err(error) => return error,
    };
    let Some(title) = args.get("title").and_then(Value::as_str) else {
        return bad_request("session rename requires a title");
    };
    match services.call(
        session_title::SERVICE_NAME,
        session_title::METHOD_RENAME,
        &json!({ "id": session_id, "title": title }),
    ) {
        Ok(reply) => {
            let snapshot = reply.get("snapshot").cloned().unwrap_or(Value::Null);
            let accepted = snapshot
                .get("title")
                .and_then(Value::as_str)
                .unwrap_or_default();
            let seq = snapshot
                .get("eventSeq")
                .and_then(Value::as_u64)
                .unwrap_or_default();
            RpcResult::value(json!({ "title": accepted, "seq": seq }))
        }
        Err(error) if error.contains("visible characters") => failure(
            "session/title-invalid",
            "session title must contain visible characters",
            json!({ "sessionId": session_id }),
        ),
        Err(error) => internal(format!("failed to rename session: {error}")),
    }
}

/// Forks one session into a live child (the dsh
/// `SessionCommandController.fork` orchestration, `commands.ts:227-320`).
///
/// The three steps the dsh api layer owns: resolve the seed over an exact
/// source prefix through `session-persistence#SESSION_FORK_SEED` (which reads
/// live-then-cold, so a cold source forks without resuming its Agent), create
/// the child Agent over that seed, and attach the child to the source's
/// Workspace.
fn fork(services: &dyn Services, args: &Value) -> RpcResult {
    let session_id = match require_string(args, "sessionId") {
        Ok(id) => id,
        Err(error) => return error,
    };
    // `atSeq` is validated before any read: the dsh `SessionSeq` brand throws
    // for a negative or non-safe-integer boundary and the adapter answers
    // `gateway/bad-request` without touching the source.
    let at_seq = match args.get("atSeq") {
        None | Some(Value::Null) => None,
        Some(value) => match value.as_u64() {
            Some(seq) => Some(seq),
            None => return bad_request("atSeq must be a non-negative safe integer"),
        },
    };
    let mut seed_request = json!({ "source": session_id });
    if let Some(at_seq) = at_seq {
        seed_request["boundary"] = json!(at_seq);
    }
    let seed_reply = match services.call(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_SESSION_FORK_SEED,
        &seed_request,
    ) {
        Ok(reply) => reply,
        Err(error) if error.contains("not found") => return session_not_found(&session_id),
        Err(error) if error.contains("no completed turn") || error.contains("does not exist") => {
            return failure(
                "session/fork-unavailable",
                error,
                json!({ "sessionId": session_id }),
            );
        }
        Err(error) => return internal(format!("failed to fork session: {error}")),
    };
    let child_id = mint_session_id();
    let seed = seed_reply.get("seed").cloned().unwrap_or_else(|| json!([]));
    let inherited = seed_reply
        .get("inheritedEventCount")
        .and_then(Value::as_u64)
        .unwrap_or_default();
    // dsh omits `cwd` from the child when the source header carries none
    // (`...(source.header.cwd === undefined ? {} : { cwd })`); it never
    // substitutes the process cwd, which would silently plant the child in a
    // directory the source never named.
    let cwd = seed_reply
        .get("cwd")
        .and_then(Value::as_str)
        .filter(|cwd| !cwd.is_empty())
        .map(str::to_owned);
    let mut meta = json!({
        "parentSession": session_id,
        "isSeeded": true,
    });
    if let Some(cwd) = &cwd {
        meta["cwd"] = json!(cwd);
    }
    if let Some(preset) = seed_reply.get("agentPreset").and_then(Value::as_str) {
        meta["agentPreset"] = json!(preset);
    }
    let mut create_request = json!({
        "sessionId": child_id,
        "seed": seed,
        "inheritedEventCount": inherited,
    });
    if let Some(cwd) = &cwd {
        create_request["cwd"] = json!(cwd);
    }
    create_request["meta"] = meta;
    // The route fields ride the composition's default model selection (the
    // dsh `agentDefaultModel.currentSelection` that `create` spreads too); an
    // absent service leaves them off and the driver reports its own
    // `has no provider/model` diagnostic rather than refusing the fork.
    let selection = default_selection(services);
    apply_default_route(&mut create_request, selection.as_ref());
    let created = match services.call(agent::SERVICE_NAME, agent::METHOD_CREATE, &create_request) {
        Ok(reply) => reply
            .get("sessionId")
            .and_then(Value::as_str)
            .unwrap_or(&child_id)
            .to_owned(),
        Err(error) => {
            return internal(format!("failed to fork session \"{session_id}\": {error}"));
        }
    };
    let source_is_subagent = seed_reply.get("origin").and_then(Value::as_str) == Some("subagent");
    if let Err(reply) = attach_forked_child(services, &session_id, &created, source_is_subagent) {
        return reply;
    }
    RpcResult::value(json!({ "sessionId": created }))
}

/// Attaches a freshly forked child beside its source. A missing Workspace (or
/// an ancestor chain that has none) is not a failure: the child is already
/// built, so the caller still answers success.
///
/// # Errors
///
/// Returns the `session/workspace-attach-failed` failure when the attach
/// itself refuses, or `gateway/internal` when the workspace resolution fails.
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn attach_forked_child(
    services: &dyn Services,
    session_id: &str,
    created: &str,
    source_is_subagent: bool,
) -> Result<(), RpcResult> {
    let workspace_id = match fork_workspace(services, session_id, source_is_subagent) {
        Ok(None) => return Ok(()),
        Ok(Some(workspace_id)) => workspace_id,
        Err(error) => {
            return Err(internal(format!(
                "failed to resolve fork workspace for session \"{session_id}\": {error}"
            )));
        }
    };
    let attach = json!({ "workspaceId": workspace_id, "sessionId": created });
    if let Err(error) = services.call(
        workspace::SERVICE_NAME,
        workspace::METHOD_ATTACH_SESSION,
        &attach,
    ) {
        return Err(failure(
            "session/workspace-attach-failed",
            format!(
                "session \"{created}\" was created but could not attach to workspace \"{workspace_id}\": {error}"
            ),
            json!({ "sessionId": created, "workspaceId": workspace_id }),
        ));
    }
    Ok(())
}

/// The default model selection every Agent creation starts from (the dsh
/// `agentDefaultModel.currentSelection`).
///
/// Returns the `{provider, model, reasoningEffort?}` document the service
/// answers, or `None` when the service is absent or refuses: the caller then
/// omits the route fields so the composition's own default applies, which is
/// the same closed state the driver's `has no provider/model` diagnostic
/// reports when nothing supplies a route.
fn default_selection(services: &dyn Services) -> Option<Value> {
    let reply = services
        .call(
            agent_default_model::SERVICE_NAME,
            agent_default_model::METHOD_CURRENT_SELECTION,
            &json!({}),
        )
        .ok()?;
    let provider = reply.get("provider").and_then(Value::as_str)?;
    let model = reply.get("model").and_then(Value::as_str)?;
    let mut selection = json!({ "provider": provider, "model": model });
    if let Some(effort) = reply.get("reasoningEffort").and_then(Value::as_str) {
        selection["reasoningEffort"] = json!(effort);
    }
    Some(selection)
}

/// Applies one default selection's route fields onto an Agent create/resume
/// request (the dsh `agentOptions` spread: every field the selection carries
/// rides under its wire key).
fn apply_default_route(request: &mut Value, selection: Option<&Value>) {
    let Some(selection) = selection else {
        return;
    };
    for key in ["provider", "model", "reasoningEffort"] {
        if let Some(value) = selection.get(key) {
            request[key] = value.clone();
        }
    }
}

/// Resolves the Workspace that should receive a fork of `session_id` (the dsh
/// `forkWorkspace`, `commands.ts:550-560`).
///
/// The source's own account wins. Only a subagent source walks its lineage
/// (dsh returns the direct lookup unchanged for `origin !== 'subagent'`); the
/// walk follows the stored `header.parentSession` chain, bounded by the
/// subagent recursion limit, and the nearest ancestor that carries an account
/// is the target.
///
/// # Errors
///
/// The workspace baseline read, or the ancestor header reads.
fn fork_workspace(
    services: &dyn Services,
    session_id: &str,
    walk_ancestors: bool,
) -> Result<Option<String>, String> {
    let baseline = services.call(
        workspace::SERVICE_NAME,
        workspace::METHOD_BASELINE,
        &json!({}),
    )?;
    let items = baseline
        .get("items")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let holder = |session: &str| -> Option<String> {
        items.iter().find_map(|item| {
            let holds = item
                .get("sessionIds")?
                .as_array()?
                .iter()
                .any(|id| id.as_str() == Some(session));
            if !holds {
                return None;
            }
            item.get("workspaceId")?.as_str().map(str::to_owned)
        })
    };
    if let Some(direct) = holder(session_id) {
        return Ok(Some(direct));
    }
    if !walk_ancestors {
        return Ok(None);
    }
    let mut cursor = session_id.to_owned();
    for _ in 0..MAX_ANCESTOR_WALK {
        let Some(header) = stored_header(services, &cursor)? else {
            return Ok(None);
        };
        let Some(parent) = header.get("parentSession").and_then(Value::as_str) else {
            return Ok(None);
        };
        if let Some(found) = holder(parent) {
            return Ok(Some(found));
        }
        parent.clone_into(&mut cursor);
    }
    Ok(None)
}

/// Admits one prompt into the target Agent inbox (the dsh `prompt`).
/// Ensures one session's Agent is live before a write that needs it (the dsh
/// `resolveAgent` resume step): a live session proceeds; a cold one resumes
/// its driver through `agent#resume` first. The resume carries the stored
/// log's latest request route when present, else omits the route fields (the
/// driver then falls back to its own defaults). A resume failure surfaces as a
/// `session/*` refusal so the caller sees the stable code, not a raw text.
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn ensure_live(services: &dyn Services, session_id: &str) -> Result<(), RpcResult> {
    // Subagent routing owns a child's identity: dsh's `resolveAgent` answers
    // `session/agent-busy` for `origin === 'subagent'` before any resume or
    // delivery, so generic session faces never continue a child. A child is
    // continued only through `subagents.prompt`, which carries the durable
    // parent authority.
    if header_origin(services, session_id).as_deref() == Some("subagent") {
        return Err(failure(
            "session/agent-busy",
            format!("session \"{session_id}\" is owned by subagent routing"),
            json!({ "reason": "use subagent delivery for this child session" }),
        ));
    }
    let live = services
        .call(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            &json!({ "sessionId": session_id }),
        )
        .ok()
        .and_then(|reply| reply.get("live").and_then(Value::as_bool))
        .unwrap_or(false);
    if live {
        return Ok(());
    }
    let mut resume = json!({ "sessionId": session_id });
    if let Ok(header) = services.call(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_REQUEST_HEADER,
        &json!({ "id": session_id }),
    ) {
        let route = header.get("header").unwrap_or(&Value::Null);
        let config = route.get("config").unwrap_or(&Value::Null);
        if let Some(provider) = config.get("provider").and_then(Value::as_str) {
            resume["provider"] = json!(provider);
        }
        if let Some(model) = config.get("model").and_then(Value::as_str) {
            resume["model"] = json!(model);
        }
        if let Some(effort) = config.get("reasoningEffort").and_then(Value::as_str) {
            resume["reasoningEffort"] = json!(effort);
        }
    }
    services
        .call(agent::SERVICE_NAME, agent::METHOD_RESUME, &resume)
        .map(|_reply| ())
        .map_err(|error| {
            if error.contains("not found") {
                failure(
                    "session/not-found",
                    format!("session \"{session_id}\" not found"),
                    json!({ "sessionId": session_id }),
                )
            } else {
                internal(format!("session resume failed: {error}"))
            }
        })
}

fn prompt(
    services: &dyn Services,
    receipts: Option<&crate::upload::Receipts>,
    args: &Value,
) -> RpcResult {
    let session_id = match require_string(args, "sessionId") {
        Ok(id) => id,
        Err(error) => return error,
    };
    let content = args
        .get("content")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    if !has_prompt_content(&content) {
        return bad_request("prompt content must include non-whitespace text or an attachment");
    }
    if let Some(zone) = args.get("clientTimeZone").and_then(Value::as_str)
        && !valid_time_zone(zone)
    {
        return failure(
            "session/invalid-time-zone",
            "clientTimeZone must be UTC or a valid IANA Area/Location name",
            json!({ "value": zone }),
        );
    }
    // A `file` part names a staged-upload receipt the upload chain (W2-f)
    // resolves through the shell's receipt table; an unresolved id keeps
    // the dsh `FILE_NOT_STAGED` refusal verbatim over both live-resume and
    // a bare block reaching the log.
    let mut claimed: std::collections::BTreeMap<String, Value> = std::collections::BTreeMap::new();
    for part in &content {
        if part.get("type").and_then(Value::as_str) != Some("file") {
            continue;
        }
        let Some(receipt_id) = part.get("receiptId").and_then(Value::as_str) else {
            return failure(
                "session/attachment-invalid",
                "File was not uploaded for this session.",
                json!({ "reason": "FILE_NOT_STAGED" }),
            );
        };
        let Some(reference) = receipts.and_then(|table| table.resolve(&session_id, receipt_id))
        else {
            return failure(
                "session/attachment-invalid",
                "File was not uploaded for this session.",
                json!({ "reason": "FILE_NOT_STAGED" }),
            );
        };
        claimed.insert(receipt_id.to_owned(), reference);
    }
    if let Err(error) = ensure_live(services, &session_id) {
        return error;
    }
    // The claimed file parts carry their durable references; the unclaimed
    // order is preserved (the dsh resolvePromptFileReceipts projection).
    let content: Vec<Value> = content
        .iter()
        .map(|part| {
            if part.get("type").and_then(Value::as_str) != Some("file") {
                return part.clone();
            }
            let receipt_id = part.get("receiptId").and_then(Value::as_str).unwrap_or("");
            claimed.get(receipt_id).map_or_else(
                || part.clone(),
                |reference| json!({ "type": "file", "attachment": reference }),
            )
        })
        .collect();
    let blocks = match admit_content(services, &content) {
        Ok(blocks) => blocks,
        Err(error) => return error,
    };
    let message = user_message(args, &blocks);
    let method = if args.get("mode").and_then(Value::as_str) == Some("steer") {
        agent::METHOD_STEER
    } else {
        agent::METHOD_FOLLOWUP
    };
    match services.call(
        agent::SERVICE_NAME,
        method,
        &json!({ "sessionId": session_id, "message": message }),
    ) {
        Ok(_reply) => RpcResult::value(json!({ "accepted": true })),
        Err(error) => failure(
            "session/agent-busy",
            "prompt rejected",
            json!({ "reason": error }),
        ),
    }
}

/// Promotes every `image` content part to a durable attachment reference
/// through `attachments#save-images` (the dsh `attachments.admitPromptContent`);
/// text and file parts pass through (a `file` part is the staged-receipt arm,
/// deferred to W2 upload).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
pub(crate) fn admit_content(
    services: &dyn Services,
    content: &[Value],
) -> Result<Vec<Value>, RpcResult> {
    let images: Vec<Value> = content
        .iter()
        .filter(|part| part.get("type").and_then(Value::as_str) == Some("image"))
        .cloned()
        .collect();
    if images.is_empty() {
        return Ok(content.to_vec());
    }
    let mut ordinary = Vec::with_capacity(images.len());
    for image in &images {
        ordinary.push(json!({
            "data": image.get("data").cloned().unwrap_or(Value::Null),
            "mediaType": image.get("mediaType").cloned().unwrap_or(Value::Null),
            "name": image.get("name").cloned().unwrap_or(Value::Null),
        }));
    }
    let reply = services
        .call(
            attachments::SERVICE_NAME,
            attachments::METHOD_SAVE_IMAGES,
            &json!({ "images": ordinary }),
        )
        .map_err(|error| {
            failure(
                "session/attachment-invalid",
                "no attachment store is mounted",
                json!({ "reason": error }),
            )
        })?;
    let Some(refs) = reply.get("refs").and_then(Value::as_array).cloned() else {
        return Err(failure(
            "session/attachment-invalid",
            "the attachment store returned no references",
            json!({ "reason": "ATTACHMENT_SAVE_FAILED" }),
        ));
    };
    if refs.len() != images.len() {
        return Err(failure(
            "session/attachment-invalid",
            "the attachment store returned a mismatched reference count",
            json!({ "reason": "ATTACHMENT_SAVE_FAILED" }),
        ));
    }
    let mut refs = refs.into_iter();
    let blocks = content
        .iter()
        .map(|part| {
            if part.get("type").and_then(Value::as_str) == Some("image") {
                let reference = refs.next().unwrap_or(Value::Null);
                json!({ "type": "image", "attachment": reference })
            } else {
                part.clone()
            }
        })
        .collect();
    Ok(blocks)
}

/// Builds the durable user message a prompt admits (the dsh
/// `createUserMessage` over `{rpcId, clientTimeZone}`).
pub(crate) fn user_message(args: &Value, blocks: &[Value]) -> Value {
    let request_id = args
        .get("requestId")
        .and_then(Value::as_str)
        .map_or_else(mint_message_id, str::to_owned);
    let mut source = serde_json::Map::new();
    source.insert("kind".to_owned(), json!("user"));
    source.insert("rpcId".to_owned(), json!(request_id));
    if let Some(zone) = args.get("clientTimeZone").and_then(Value::as_str) {
        source.insert("clientTimeZone".to_owned(), json!(zone));
    }
    json!({
        "role": "user",
        "id": mint_message_id(),
        "content": blocks,
        "source": Value::Object(source),
    })
}

/// Whether prompt content carries non-whitespace text or an attachment
/// (the dsh `hasPromptContent`).
pub(crate) fn has_prompt_content(content: &[Value]) -> bool {
    content
        .iter()
        .any(|part| match part.get("type").and_then(Value::as_str) {
            Some("text") => part
                .get("text")
                .and_then(Value::as_str)
                .is_some_and(|text| !text.trim().is_empty()),
            Some(_) => true,
            None => false,
        })
}

/// Whether one zone string is `UTC` or a syntactically valid IANA name (the
/// dsh `canonicalClientTimeZone` gate without the host tz database: the
/// accepted grammar is enforced, alias resolution is deferred to the reader).
pub(crate) fn valid_time_zone(zone: &str) -> bool {
    if zone.is_empty() || zone.trim() != zone {
        return false;
    }
    if zone == "UTC" {
        return true;
    }
    // An IANA name is `Area/Location` (or deeper); every segment must be
    // identifier-shaped, so a trailing/leading slash or an empty middle is a
    // refusal.
    let segments: Vec<&str> = zone.split('/').collect();
    segments.len() >= 2 && segments.iter().all(|segment| segment_ok(segment))
}

/// Whether one zone path segment is `[A-Za-z][A-Za-z0-9_+.-]*`-shaped.
fn segment_ok(segment: &str) -> bool {
    let mut chars = segment.chars();
    matches!(chars.next(), Some(first) if first.is_ascii_alphabetic())
        && chars.all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '+' | '.' | '-'))
}

/// Cancels one live Agent turn, retaining pending inbox work (the dsh
/// `cancel` with `keepInbox: true`).
fn cancel(services: &dyn Services, args: &Value) -> RpcResult {
    let session_id = match require_string(args, "sessionId") {
        Ok(id) => id,
        Err(error) => return error,
    };
    let live = services
        .call(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            &json!({ "sessionId": session_id }),
        )
        .ok()
        .and_then(|reply| reply.get("live").and_then(Value::as_bool))
        .unwrap_or(false);
    if !live {
        return failure(
            "session/not-found",
            format!("session \"{session_id}\" not found (not attached)"),
            json!({ "sessionId": session_id }),
        );
    }
    match services.call(
        agent::SERVICE_NAME,
        agent::METHOD_CANCEL,
        &json!({ "sessionId": session_id, "cause": { "kind": "user" }, "keepInbox": true }),
    ) {
        Ok(_reply) => RpcResult::value(json!({ "accepted": true })),
        Err(error) => internal(format!("cancel failed: {error}")),
    }
}

/// Mutates one still-pending queue occurrence (the dsh `updateQueue`).
fn update_queue(services: &dyn Services, args: &Value) -> RpcResult {
    let session_id = match require_string(args, "sessionId") {
        Ok(id) => id,
        Err(error) => return error,
    };
    let item_id = match require_string(args, "itemId") {
        Ok(id) => id,
        Err(error) => return error,
    };
    let Some(action) = args.get("action").filter(|value| value.is_object()) else {
        return bad_request("updateQueue requires an action object");
    };
    let kind = action
        .get("kind")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let wire_action = match kind {
        "edit" => {
            let content = action
                .get("content")
                .and_then(Value::as_array)
                .cloned()
                .unwrap_or_default();
            if content
                .iter()
                .any(|block| block.get("type").and_then(Value::as_str) != Some("text"))
            {
                return failure(
                    "session/attachment-invalid",
                    "queue edits accept text content only",
                    json!({ "reason": "QUEUE_EDIT_NON_TEXT" }),
                );
            }
            if !has_prompt_content(&content) {
                return bad_request("queue edit content must include non-whitespace text");
            }
            json!({ "kind": "edit", "content": content })
        }
        "remove" => json!({ "kind": "remove" }),
        "steer" => json!({ "kind": "steer" }),
        other => return bad_request(format!("unknown queue action {other:?}")),
    };
    let child = header_origin(services, &session_id).as_deref() == Some("subagent");
    if child && let Err(error) = queue_subagent_admission(services, &session_id) {
        return error;
    }
    if !child && let Err(error) = ensure_live(services, &session_id) {
        return error;
    }
    match services.call(
        agent::SERVICE_NAME,
        agent::METHOD_INBOX_MUTATE,
        &json!({ "sessionId": session_id, "itemId": item_id, "action": wire_action }),
    ) {
        Ok(reply) => {
            let found = reply.get("found").and_then(Value::as_bool).unwrap_or(false);
            if reply
                .get("steerUnavailable")
                .and_then(Value::as_bool)
                .unwrap_or(false)
            {
                return failure(
                    "session/steer-unavailable",
                    "current turn no longer accepts steering",
                    json!({ "itemId": item_id }),
                );
            }
            if found {
                RpcResult::value(json!({ "accepted": true }))
            } else {
                failure(
                    "session/queue-item-not-found",
                    "queued item is no longer pending",
                    json!({ "itemId": item_id }),
                )
            }
        }
        Err(error) => internal(format!("queue mutation failed: {error}")),
    }
}

/// Admits only a live, continuable child (never activates cold child state).
#[expect(
    clippy::result_large_err,
    reason = "the adapter's structured transport refusal is intentional"
)]
fn queue_subagent_admission(services: &dyn Services, session_id: &str) -> Result<(), RpcResult> {
    let identity = services.call(
        session_projections::SERVICE_NAME,
        session_projections::METHOD_STATE_OF,
        &json!({"id": session_id, "key": "subagent"}),
    );
    let continuable = identity
        .ok()
        .and_then(|reply| reply.get("state").and_then(Value::as_object).cloned())
        .and_then(|state| state.get("mode").and_then(Value::as_str).map(str::to_owned))
        .as_deref()
        == Some("continuable");
    let live = services
        .call(
            agent::SERVICE_NAME,
            agent::METHOD_LIVE,
            &json!({"sessionId": session_id}),
        )
        .ok()
        .and_then(|reply| reply.get("live").and_then(Value::as_bool))
        .unwrap_or(false);
    if continuable && live {
        return Ok(());
    }
    Err(failure(
        "session/agent-busy",
        format!("session \"{session_id}\" is owned by subagent routing"),
        json!({"reason": "subagent continuation is unavailable"}),
    ))
}

/// Installs one session-local model selection (the dsh `selectModel`).
fn select_model(services: &dyn Services, args: &Value) -> RpcResult {
    let session_id = match require_string(args, "sessionId") {
        Ok(id) => id,
        Err(error) => return error,
    };
    let provider = match require_string(args, "provider") {
        Ok(value) => value,
        Err(error) => return error,
    };
    let model = match require_string(args, "model") {
        Ok(value) => value,
        Err(error) => return error,
    };
    let reasoning_effort = args
        .get("reasoningEffort")
        .and_then(Value::as_str)
        .map(str::to_owned);
    if let Err(error) = ensure_live(services, &session_id) {
        return error;
    }
    let mut options = json!({ "sessionId": session_id, "provider": provider, "model": model });
    if let Some(effort) = &reasoning_effort {
        options["reasoningEffort"] = json!(effort);
    }
    match services.call(agent::SERVICE_NAME, agent::METHOD_SET_OPTIONS, &options) {
        Ok(_reply) => {
            let mut selected = json!({ "provider": provider, "model": model });
            if let Some(effort) = &reasoning_effort {
                selected["reasoningEffort"] = json!(effort);
            }
            // The dsh `selectForNextRequest` durable record: `model/selection`
            // makes the pick survive a reload and feeds the `modelSelection`
            // projection's pending slot (dsh agent.ts:339-341). A failed
            // append does not undo the applied selection — dsh warns and
            // keeps the live pick, so the caller's success stands.
            if let Err(error) = services.call(
                session_persistence::SERVICE_NAME,
                session_persistence::METHOD_SESSION_APPEND,
                &json!({ "id": session_id, "type": "model/selection", "data": selected }),
            ) {
                let _ = writeln!(
                    std::io::stderr(),
                    "fr-web-api: model/selection append failed ({error}); the live pick stands"
                );
            }
            RpcResult::value(json!({ "selected": selected }))
        }
        Err(error) => failure(
            "session/model-unavailable",
            error,
            json!({ "provider": provider, "model": model }),
        ),
    }
}

/// Picks the first available model as the default (the dsh
/// `initializeDefaultModel`); a build with no configured provider answers
/// `session/provider-models-unavailable`.
fn initialize_default_model(services: &dyn Services) -> RpcResult {
    let catalog = model_catalog(services);
    let RpcResult::Ok(success) = &catalog else {
        return catalog;
    };
    let Some(value) = &success.value else {
        return RpcResult::void();
    };
    let first = value
        .get("groups")
        .and_then(Value::as_array)
        .and_then(|groups| {
            groups.iter().find_map(|group| {
                let provider = group.get("id")?.as_str()?;
                let model = group
                    .get("models")?
                    .as_array()?
                    .first()?
                    .get("id")?
                    .as_str()?;
                Some((provider.to_owned(), model.to_owned()))
            })
        });
    let Some((provider, model)) = first else {
        return failure(
            "session/provider-models-unavailable",
            "no provider advertises an available model",
            json!({}),
        );
    };
    RpcResult::value(json!({ "selected": { "provider": provider, "model": model } }))
}

/// Verifies one workspace path and opens it on the Host desktop (the dsh
/// `openWorkspacePath`). fr has no native opener, so a verified path answers
/// the fr-true structured unavailability rather than fabricating `opened`.
fn open_workspace_path(args: &Value) -> RpcResult {
    let path = args.get("path").and_then(Value::as_str).unwrap_or_default();
    if path.is_empty() {
        return bad_request("A non-empty file path is required");
    }
    failure(
        "gateway/internal",
        "path open failed: this Host exposes no native desktop opener",
        json!({}),
    )
}

// ---- shared helpers --------------------------------------------------

/// Reads one session's whole log (the dsh `inspect`/`inspectApiSession`
/// read: `ctx.sessionQuery.observeSession`).
///
/// The observation face is live-first (`session-query`'s `observe`):
/// `{source: "live"|"prepared", header, inheritedEventCount, events}`. Going
/// through it — rather than the persistence cold read — is what keeps the
/// follow snapshot's cursor equal to the live bus sequence: the cold read
/// serves disk batches that lag the live log and synthesize open-turn closers,
/// so a snapshot taken from it hands the gateway a cursor the next live event
/// then skips past (`session event stream skipped seq N`).
///
/// The reply is reshaped into the `{header, inheritedEventCount, events}`
/// document every reader in this module already consumes.
fn read_log(services: &dyn Services, session_id: &str) -> Result<Option<Value>, String> {
    let reply = match services.call(
        session_query::SERVICE_NAME,
        session_query::METHOD_OBSERVE,
        &json!({ "id": session_id }),
    ) {
        Ok(reply) => reply,
        // An absent session is the query face's not-found refusal, not a
        // transport fault: the callers below map `Ok(None)` to
        // `session/not-found` (the dsh not-found arm), so swallowing this
        // one code keeps that behavior while every real fault still surfaces
        // as `gateway/internal`.
        Err(error) if error.contains("SESSION_QUERY_SESSION_NOT_FOUND") => return Ok(None),
        Err(error) => return Err(error),
    };
    if reply.get("header").is_none_or(Value::is_null) {
        return Ok(None);
    }
    let mut log = serde_json::Map::new();
    log.insert(
        "header".to_owned(),
        reply.get("header").cloned().unwrap_or(Value::Null),
    );
    log.insert(
        "inheritedEventCount".to_owned(),
        reply
            .get("inheritedEventCount")
            .cloned()
            .unwrap_or_else(|| json!(0)),
    );
    log.insert(
        "events".to_owned(),
        reply.get("events").cloned().unwrap_or_else(|| json!([])),
    );
    Ok(Some(Value::Object(log)))
}

/// One stored session header's `origin` word (`None` when the read fails or
/// the header carries none).
fn header_origin(services: &dyn Services, session_id: &str) -> Option<String> {
    let header = stored_header(services, session_id).ok().flatten()?;
    header
        .get("origin")
        .and_then(Value::as_str)
        .map(str::to_owned)
}

/// Reads one stored session's header row (`None` when absent).
fn stored_header(services: &dyn Services, session_id: &str) -> Result<Option<Value>, String> {
    let listing = services.call(
        session_persistence::SERVICE_NAME,
        session_persistence::METHOD_PERSISTED_LIST,
        &json!({}),
    )?;
    Ok(listing
        .get("sessions")
        .and_then(Value::as_array)
        .and_then(|rows| {
            rows.iter().find_map(|row| {
                let header = row.get("header")?;
                let id = header.get("id").and_then(Value::as_str)?;
                (id == session_id).then(|| header.clone())
            })
        }))
}

/// The `sessionId` (or the child's `childSessionId`) one address names.
fn session_id_of_address(address: Option<&Value>) -> Option<String> {
    let address = address?;
    let key = match address.get("kind").and_then(Value::as_str) {
        Some("subagent") => "childSessionId",
        _ => "sessionId",
    };
    address
        .get(key)
        .and_then(Value::as_str)
        .filter(|id| !id.is_empty())
        .map(str::to_owned)
}

/// A `session/not-found` failure for one id.
fn session_not_found(session_id: &str) -> RpcResult {
    failure(
        "session/not-found",
        format!("session \"{session_id}\" not found"),
        json!({ "sessionId": session_id }),
    )
}

/// The default session directory (the process cwd; the dsh `process.cwd()`).
fn default_cwd() -> String {
    std::env::current_dir()
        .ok()
        .and_then(|path| path.to_str().map(str::to_owned))
        .unwrap_or_else(|| "/".to_owned())
}

/// Mints one session identity (the dsh `session-${randomUUID()}`).
fn mint_session_id() -> String {
    format!("session-{}", uuid::Uuid::new_v4())
}

/// Mints one message identity.
pub(crate) fn mint_message_id() -> String {
    uuid::Uuid::new_v4().to_string()
}

// ---- access resources ------------------------------------------------

/// Reads the session id one session-scoped call addresses.
///
/// This is the gateway's `resources` reader face (`webApi#session-resource`): the
/// payload is `{args:[<args doc>]}`, the answer `{resources:[<sessionId>]}` or an
/// empty list when the call names no session (so the gateway refuses
/// `resource-invalid` rather than judging against `global`).
#[must_use]
pub fn session_resource(args: &[Value]) -> Value {
    let addressed = args.first().and_then(|args| {
        args.get("address")
            .and_then(|address| session_id_of_address(Some(address)))
            .or_else(|| {
                args.get("sessionId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            })
            // The interaction/aux lookup field (the dsh `lookup: agent` wire
            // name) contributes the same session resource kind.
            .or_else(|| {
                args.get("agentId")
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            })
            // The workspaceFiles scope lookup field (the dsh
            // `lookup: workspaceFileScope` wire name; W4-a) — the session id
            // rides nested inside the scope object.
            .or_else(|| {
                args.get("workspaceFileScope")
                    .and_then(|scope| scope.get("sessionId"))
                    .and_then(Value::as_str)
                    .filter(|id| !id.is_empty())
                    .map(str::to_owned)
            })
    });
    json!({ "resources": addressed.map(|id| vec![id]).unwrap_or_default() })
}

// ---- stream endpoints ------------------------------------------------

/// One stream open's outcome: the opening frames and the live-tail subscription
/// (the gateway owns the tail, since it already listens to the event bus).
#[derive(Debug)]
pub struct StreamOpen {
    /// The opening frames the gateway queues before it starts the tail.
    pub frames: Vec<Value>,
    /// The subscription continuing the stream, or `None` for a fire-and-forget
    /// open (the gateway then queues `end`).
    pub tail: Option<StreamTail>,
}

/// The live tail an adapter reports for a stream endpoint.
#[derive(Debug)]
pub enum StreamTail {
    /// A `session.follow` tail: one session's durable events.
    Follow(crate::descriptors::FollowSubscription),
    /// A `session.control` tail: the host-wide projection broadcast (no single
    /// session; the gateway filters each frame against the opener's principal).
    Control,
}

/// Dispatches one `session/*` stream endpoint, answering `Some` when this
/// namespace owns it and `None` otherwise.
///
/// # Errors
///
/// A domain failure surfaces as the wire error the gateway reports; the gateway
/// maps an `Err` to that error frame.
pub fn dispatch_stream(
    services: &dyn Services,
    call: Call<'_>,
) -> Option<Result<StreamOpen, RpcError>> {
    let (namespace, method) = fr_wire::web_rpc::parse_endpoint(call.endpoint)?;
    if namespace != "session" {
        return None;
    }
    Some(match method {
        "follow" => follow(services, call.args).map_err(|result| match result {
            RpcResult::Err(failure) => failure.error,
            RpcResult::Ok(_) => RpcError::plain(
                fr_wire::web_rpc::CODE_INTERNAL,
                "session follow answered an unary result on the stream path",
            ),
        }),
        "control" => control(services).map_err(|result| match result {
            RpcResult::Err(failure) => failure.error,
            RpcResult::Ok(_) => RpcError::plain(
                fr_wire::web_rpc::CODE_INTERNAL,
                "session control answered an unary result on the stream path",
            ),
        }),
        other => Err(RpcError::at_endpoint(
            fr_wire::web_rpc::CODE_INVOCATION_UNAVAILABLE,
            call.endpoint,
            format!("session stream method {other:?} is not exported by this build"),
        )),
    })
}

/// Validates one history window (the dsh `validateHistoryWindow`, shared by
/// `page` and `follow`).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document; boxing it would only relocate the same bytes"
)]
fn validate_history_window(args: &Value) -> Result<(), RpcResult> {
    if let Some(max) = args.get("maxMessages").and_then(Value::as_i64)
        && max <= 0
    {
        return Err(bad_request("maxMessages must be a positive safe integer"));
    }
    let Some(window) = args.get("turnWindow").filter(|value| value.is_object()) else {
        return Ok(());
    };
    let max_messages = args
        .get("maxMessages")
        .and_then(Value::as_i64)
        .unwrap_or(50);
    if let Some(min) = window.get("minMessages").and_then(Value::as_i64)
        && (min <= 0 || min > max_messages)
    {
        return Err(bad_request(
            "turnWindow.minMessages must be a positive safe integer no greater than maxMessages",
        ));
    } else if window
        .get("minMessages")
        .is_some_and(|value| !value.is_i64())
    {
        return Err(bad_request(
            "turnWindow.minMessages must be a positive safe integer no greater than maxMessages",
        ));
    }
    if let Some(min_turns) = window.get("minTurns").and_then(Value::as_i64)
        && min_turns <= 0
    {
        return Err(bad_request(
            "turnWindow.minTurns must be a positive safe integer",
        ));
    } else if window.get("minTurns").is_some_and(|value| !value.is_i64()) {
        return Err(bad_request(
            "turnWindow.minTurns must be a positive safe integer",
        ));
    }
    Ok(())
}

/// The `session.follow` stream endpoint (the dsh `SessionHistoryController.follow`):
/// one opening snapshot plus a durable live tail.
///
/// The gateway folds the assistant state and appends the tail frames, so this arm
/// returns the opening frames and a [`FollowSubscription`] rather than streaming
/// itself (a cross-dylib call cannot push to a socket).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn follow(services: &dyn Services, args: &Value) -> Result<StreamOpen, RpcResult> {
    validate_history_window(args)?;
    let address = args.get("address").filter(|value| value.is_object());
    let Some(session_id) = session_id_of_address(address) else {
        return Err(bad_request(
            "address must carry sessionId or childSessionId",
        ));
    };
    let log = match read_log(services, &session_id) {
        Ok(Some(log)) => log,
        Ok(None) => return Err(address_not_found(address, &session_id)),
        Err(error) => return Err(internal(format!("session follow read failed: {error}"))),
    };
    let header = log.get("header").cloned().unwrap_or(Value::Null);
    validate_address(
        services,
        address,
        &header,
        log.get("inheritedEventCount")
            .and_then(Value::as_u64)
            .unwrap_or(0),
        &session_id,
    )?;
    let events = log
        .get("events")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let cursor = events
        .iter()
        .filter_map(|event| event.get("seq").and_then(Value::as_u64))
        .max()
        .map_or(-1_i64, |seq| i64::try_from(seq).unwrap_or(-1));
    // The opening page uses the same pagination as `session.page` at
    // `throughSeq=cursor` (dsh `paginate(events, undefined, maxMessages, cursor)`).
    let max_messages = usize::try_from(
        args.get("maxMessages")
            .and_then(Value::as_u64)
            .unwrap_or(50),
    )
    .unwrap_or(50);
    let ceiling = usize::try_from(cursor.saturating_add(1).max(0)).unwrap_or(0);
    let (records, has_more) = paginate(&events, ceiling, max_messages, TurnWindow::from_args(args));
    let assistant_stream = args
        .get("assistantStream")
        .and_then(Value::as_bool)
        .unwrap_or(false);
    let mut snapshot = serde_json::Map::new();
    snapshot.insert("type".to_owned(), json!("snapshot"));
    snapshot.insert("header".to_owned(), header);
    snapshot.insert("cursor".to_owned(), json!(cursor));
    snapshot.insert("records".to_owned(), Value::Array(records));
    snapshot.insert("hasMore".to_owned(), json!(has_more));
    snapshot.insert(
        "projections".to_owned(),
        json!({ "asOfSeq": cursor.max(0), "values": {} }),
    );
    Ok(StreamOpen {
        frames: vec![Value::Object(snapshot)],
        tail: Some(StreamTail::Follow(crate::descriptors::FollowSubscription {
            session_id,
            next_seq: cursor.saturating_add(1),
            include_assistant: assistant_stream,
        })),
    })
}

/// The `session.control` stream endpoint (the dsh `SessionControlController.control`):
/// one opening baseline of every visible projection block, then (via the
/// gateway's projection broadcast) replacement frames.
///
/// The baseline is computed **unfiltered** here: the gateway owns the access
/// authority and the opener's principal, so it filters each session block against
/// the opener before queueing (dsh filters inside `control()`, but a cross-dylib
/// adapter has no principal and no access face — the gateway is the only layer
/// that can decide without a second policy owner).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn control(services: &dyn Services) -> Result<StreamOpen, RpcResult> {
    let blocks = projection_baseline(services)?;
    let baseline = json!({
        "type": "baseline",
        "value": { "projections": blocks },
    });
    Ok(StreamOpen {
        frames: vec![baseline],
        tail: Some(StreamTail::Control),
    })
}

/// The per-session projection baseline (`sessionId → {asOfSeq, values}`) for the
/// host's visible sessions (the dsh `projectionBaseline`).
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document and is intentionally rich; boxing it would only relocate the same bytes"
)]
fn projection_baseline(services: &dyn Services) -> Result<Value, RpcResult> {
    let listing = services
        .call(
            session_persistence::SERVICE_NAME,
            session_persistence::METHOD_PERSISTED_LIST,
            &json!({}),
        )
        .map_err(|error| internal(format!("session control baseline listing failed: {error}")))?;
    let rows = listing
        .get("sessions")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    // The baseline covers LIVE sessions only (the dsh `control.ts::baseline`
    // walks `ctx.sessions.list()`, the live store, never the persisted
    // listing). A stored session gets its blocks from the follow opening
    // snapshot and the `session/projections` read instead. Reading a stored
    // session's checkpoint here folded its whole log on disk — a host with N
    // stored sessions paid N log decodes on every control open (the boot
    // stall).
    let candidate_ids: Vec<&str> = rows
        .iter()
        .filter_map(|row| row.get("header"))
        .filter_map(|header| header.get("id").and_then(Value::as_str))
        .collect();
    // A live-set error is a genuine agent-service failure, not "no live
    // sessions" (an empty answer is `{"live": {}}` with OK); propagating it
    // keeps a control open from silently serving an empty baseline. With no
    // candidates there is nothing to probe.
    let live = if candidate_ids.is_empty() {
        json!({})
    } else {
        services
            .call(
                agent::SERVICE_NAME,
                agent::METHOD_LIVE_SET,
                &json!({ "sessionIds": candidate_ids }),
            )
            .map_err(|error| internal(format!("session control liveness probe failed: {error}")))?
            .get("live")
            .cloned()
            .unwrap_or_else(|| json!({}))
    };
    let mut blocks = serde_json::Map::new();
    for row in rows {
        let Some(header) = row.get("header") else {
            continue;
        };
        let Some(session_id) = header.get("id").and_then(Value::as_str) else {
            continue;
        };
        // A live session's checkpoint advances its cells over the live
        // in-memory log (cheap); a stored one is skipped entirely.
        if !live
            .get(session_id)
            .and_then(Value::as_bool)
            .unwrap_or(false)
        {
            continue;
        }
        let block = services
            .call(
                session_projections::SERVICE_NAME,
                session_projections::METHOD_CHECKPOINT,
                &json!({ "id": session_id }),
            )
            .map_or_else(
                |_| json!({ "asOfSeq": 0, "values": {} }),
                |reply| {
                    // A session with no projection rows still gets a block (an
                    // empty value at the row watermark), never a missing key.
                    view_rows(services, reply.get("rows")).map_or_else(
                        || json!({ "asOfSeq": 0, "values": {} }),
                        |(values, as_of)| json!({ "asOfSeq": as_of, "values": values }),
                    )
                },
            );
        blocks.insert(session_id.to_owned(), block);
    }
    Ok(Value::Object(blocks))
}

/// The `session.attachment` unary endpoint (the dsh `commands.attachment`): read
/// one image proven reachable from the addressed session's log.
///
/// The staged upload receipt is never an authorization token: only an attachment
/// the session log already references can be read.
fn attachment(services: &dyn Services, args: &Value) -> RpcResult {
    let session_id = match require_string(args, "sessionId") {
        Ok(id) => id,
        Err(error) => return error,
    };
    let attachment_id = match require_string(args, "attachmentId") {
        Ok(id) => id,
        Err(error) => return error,
    };
    let log = match read_log(services, &session_id) {
        Ok(Some(log)) => log,
        Ok(None) => return session_not_found(&session_id),
        Err(error) => {
            return internal(format!(
                "attachment authorization unavailable for session \"{session_id}\": {error}"
            ));
        }
    };
    let events = log
        .get("events")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    let Some(reference) = referenced_image(&events, &attachment_id) else {
        return failure(
            "session/attachment-invalid",
            "Image is not referenced by this session.",
            json!({ "reason": "ATTACHMENT_NOT_REFERENCED" }),
        );
    };
    match services.call(
        attachments::SERVICE_NAME,
        attachments::METHOD_READ_IMAGE,
        &json!({ "ref": reference }),
    ) {
        Ok(reply) => {
            let stored = reply.get("ref").cloned().unwrap_or(reference);
            let data = reply.get("data").cloned().unwrap_or(Value::Null);
            RpcResult::value(json!({ "attachment": stored, "data": data }))
        }
        // The read face answers `AttachmentError` as `{error:{code}}`; any other
        // failure is internal and never echoes a host path.
        Err(error) => attachment_error_code(&error).map_or_else(
            || internal("Unable to read image attachment."),
            |reason| {
                failure(
                    "session/attachment-invalid",
                    "Image is not available.",
                    json!({ "reason": reason }),
                )
            },
        ),
    }
}

/// Finds an image block in the log events whose attachment id matches (the dsh
/// `referencedImage`/`imageInEvent`).
fn referenced_image(events: &[Value], attachment_id: &str) -> Option<Value> {
    events
        .iter()
        .find_map(|event| image_in_event(event, attachment_id))
}

/// The `attachment` reference of one `image` content block in an event, when its
/// `attachmentId` matches (the dsh `imageInEvent`).
///
/// dsh reads the first-party content field each event type declares: `content`
/// for user/tool-dispatch messages, `message.content` for system/developer/tool
/// results, `inserted[].content` for inbox splices, and `summary`/`rawOutput`
/// for compaction. fr stores the same payloads under `data`, so the switch must
/// mirror dsh or a genuinely-referenced image is reported unreadable.
fn image_in_event(event: &Value, attachment_id: &str) -> Option<Value> {
    let data = event.get("data")?;
    let kind = event
        .get("type")
        .and_then(Value::as_str)
        .unwrap_or_default();
    match kind {
        "user/message" | "tool/ptc-dispatch" => {
            image_in_content(data.get("content"), attachment_id)
        }
        "system/message" | "developer/message" | "tool/result" | "team/message/queued" => {
            image_in_content(
                data.get("message")
                    .and_then(|message| message.get("content")),
                attachment_id,
            )
        }
        "agent/inbox/spliced" => data
            .get("inserted")
            .and_then(Value::as_array)
            .into_iter()
            .flatten()
            .find_map(|message| image_in_content(message.get("content"), attachment_id)),
        "compaction/summary" => image_in_content(data.get("summary"), attachment_id)
            .or_else(|| image_in_content(data.get("rawOutput"), attachment_id)),
        "assistant/message" => image_in_content(
            data.get("message")
                .and_then(|message| message.get("content")),
            attachment_id,
        ),
        _ => None,
    }
}

/// The matching image reference inside one content array (the dsh `imageBlockIn`).
fn image_in_content(content: Option<&Value>, attachment_id: &str) -> Option<Value> {
    content?.as_array()?.iter().find_map(|block| {
        if block.get("type").and_then(Value::as_str) != Some("image") {
            return None;
        }
        let reference = block.get("attachment")?;
        reference
            .get("attachmentId")
            .and_then(Value::as_str)
            .is_some_and(|id| id == attachment_id)
            .then(|| reference.clone())
    })
}

/// The `AttachmentError` code carried by one failed read (the dsh
/// `error.code` on an `AttachmentError`), or `None` for a non-attachment failure.
///
/// The read face answers a failure with a `{attachmentError:{code,message}}`
/// body. The direct face surfaces that body verbatim as the error string; a
/// dougong transport wrapper may embed it inside a `{code,class,message}`
/// document whose `message` carries the body. Both are searched, so a genuine
/// `AttachmentError` keeps its code instead of collapsing to `gateway/internal`.
fn attachment_error_code(error: &str) -> Option<String> {
    fn code_of(document: &Value) -> Option<String> {
        document
            .get("attachmentError")
            .and_then(|body| body.get("code"))
            .and_then(Value::as_str)
            .map(str::to_owned)
    }
    let start = error.find('{')?;
    let document: Value = serde_json::from_str(&error[start..]).ok()?;
    code_of(&document).or_else(|| {
        // A nested transport wrapper: the attachment body rides in `message`.
        document
            .get("message")
            .and_then(Value::as_str)
            .and_then(attachment_error_code)
    })
}

/// The not-found error for one address (a `subagent` address names its parent).
fn address_not_found(address: Option<&Value>, session_id: &str) -> RpcResult {
    if is_subagent_address(address) {
        let parent = address
            .and_then(|value| value.get("parentSessionId"))
            .and_then(Value::as_str)
            .unwrap_or_default();
        failure(
            "subagent/not-found",
            "subagent is unavailable",
            json!({ "parentSessionId": parent, "childSessionId": session_id }),
        )
    } else {
        session_not_found(session_id)
    }
}

/// Whether one address is a `subagent` shape.
fn is_subagent_address(address: Option<&Value>) -> bool {
    address
        .and_then(|value| value.get("kind"))
        .and_then(Value::as_str)
        == Some("subagent")
}

/// Validates a `subagent` address against the log header (dsh `validateAddress`):
/// the child must belong to the named parent.
#[expect(
    clippy::result_large_err,
    reason = "RpcResult is the wire error document; boxing it would only relocate the same bytes"
)]
fn validate_address(
    services: &dyn Services,
    address: Option<&Value>,
    header: &Value,
    inherited_event_count: u64,
    session_id: &str,
) -> Result<(), RpcResult> {
    // A plain session address must not name a child: the timeline read
    // routes children through their durable parent (the dsh
    // `session/agent-busy` arm with the `use subagent delivery` reason).
    if !is_subagent_address(address) {
        if header.get("origin").and_then(Value::as_str) == Some("subagent") {
            return Err(failure(
                "session/agent-busy",
                "subagent Sessions require their durable parent address",
                json!({ "reason": "use subagent delivery for this child session" }),
            ));
        }
        return Ok(());
    }
    let Some(address) = address else {
        return Ok(());
    };
    let parent = address
        .get("parentSessionId")
        .and_then(Value::as_str)
        .unwrap_or_default();
    let actual_parent = header
        .get("parentSession")
        .and_then(Value::as_str)
        .unwrap_or_default();
    if actual_parent != parent {
        return Err(failure(
            "subagent/unauthorized",
            "subagent does not belong to the supplied parent",
            json!({ "childSessionId": session_id }),
        ));
    }
    // The descriptor identity gates the rest (dsh `validateAddress`).
    //
    // A projection read that FAILS is a wiring fault, not a corrupt child: the
    // dsh chain (`ctx.sessionProjections.snapshot`, in-process) has no such
    // failure mode, so a cross-plugin transport error must not be reported as
    // `corrupt` — that would point the operator at a healthy log forever.
    let reply = match services.call(
        session_projections::SERVICE_NAME,
        session_projections::METHOD_STATE_OF,
        &json!({ "id": session_id, "key": "subagent" }),
    ) {
        Ok(reply) => reply,
        Err(error) => {
            return Err(internal(format!(
                "subagent identity read failed for \"{session_id}\": {error}"
            )));
        }
    };
    let identity = reply.get("state").cloned().unwrap_or(Value::Null);
    if identity.is_null() {
        return Err(failure(
            "subagent/catalog-diagnostic",
            "subagent descriptor is corrupt",
            json!({
                "parentSessionId": parent,
                "childSessionId": session_id,
                "reason": "corrupt",
            }),
        ));
    }
    // dsh's other diagnostic arm: an identity folded from a FORK-INHERITED
    // ancestor descriptor (`seq < inheritedEventCount`) is not the child's own
    // fact, so the row is `unsupported` until the child writes its own.
    let identity_seq = identity.get("seq").and_then(Value::as_u64);
    if identity_seq.is_some_and(|seq| seq < inherited_event_count) {
        return Err(failure(
            "subagent/catalog-diagnostic",
            "subagent descriptor is unavailable",
            json!({
                "parentSessionId": parent,
                "childSessionId": session_id,
                "reason": "unsupported",
            }),
        ));
    }
    if let Some(identity) = identity.as_object() {
        let mode = address.get("mode").and_then(Value::as_str);
        let identity_mode = identity.get("mode").and_then(Value::as_str);
        if mode.is_some_and(|mode| mode != "unknown" && Some(mode) != identity_mode) {
            return Err(failure(
                "subagent/unauthorized",
                "subagent mode does not match the supplied address",
                json!({ "childSessionId": session_id }),
            ));
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
