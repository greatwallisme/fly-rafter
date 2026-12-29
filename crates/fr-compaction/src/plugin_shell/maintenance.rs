use super::{
    HostLink, RecoverHook, RemoteMeter, ShellState, SummarizeHook, log_warn, log_warn_global,
};
use crate::engine::compact_now;
use crate::region::CompactionError;
use crate::region::RegionDeps;
use crate::summarizer::CompactionFailure;
use crate::types::ManualCompactionError;
use crate::types::ManualCompactionErrorCode;
use serde::Deserialize;
use serde_json::Value;

/// The open maintenance window facts one compact-now job works under
/// (the dsh `runMaintenance` job's `agentSignal`; the capability token
/// the loop minted at BEGIN).
#[derive(Debug, Clone)]
pub(super) struct MaintenanceWindow {
    pub(super) session_id: String,
    pub(super) token: String,
}

/// The open maintenance window with its close obligation (the dsh
/// `runMaintenance` `finally`): dropping the guard closes the window on
/// the loop face, so a panic inside the transaction or an early return
/// cannot strand the session's idle admission — the loop would then
/// answer every BEGIN with the busy refusal until the process restarts.
///
/// The explicit [`WindowGuard::close`] is the normal path and keeps the
/// close refusal loud (an open window is an fr bug); the `Drop` arm is
/// the unwind path and only reports the refusal to the warn sink.
pub(super) struct WindowGuard<'a> {
    pub(super) link: &'a HostLink,
    pub(super) window: Option<MaintenanceWindow>,
}

impl<'a> WindowGuard<'a> {
    pub(super) const fn open(link: &'a HostLink, session_id: String, token: String) -> Self {
        Self {
            link,
            window: Some(MaintenanceWindow { session_id, token }),
        }
    }

    /// The window facts the job body polls and hands to the summarizer.
    pub(super) const fn window(&self) -> &MaintenanceWindow {
        self.window
            .as_ref()
            .expect("the guard owns the window until it closes")
    }

    /// Closes the window and surfaces the loop refusal (the dsh finally's
    /// loud failure).
    ///
    /// # Errors
    ///
    /// The loop's close refusal.
    pub(super) fn close(mut self) -> Result<(), String> {
        match self.window.take() {
            Some(window) => maintenance_end(self.link, &window.session_id, &window.token),
            None => Ok(()),
        }
    }
}

impl Drop for WindowGuard<'_> {
    fn drop(&mut self) {
        let Some(window) = self.window.take() else {
            return;
        };
        if let Err(error) = maintenance_end(self.link, &window.session_id, &window.token) {
            log_warn_global(&format!(
                "manual compaction maintenance window close failed: {error}"
            ));
        }
    }
}

/// Opens the remote maintenance window (the dsh `runMaintenance`
/// admission): the loop face's refusal is the busy class by construction
/// (a running turn or another open window), so the caller maps every
/// rejection onto the dsh busy error verbatim.
pub(super) fn maintenance_begin(link: &HostLink, session_id: &str) -> Result<String, String> {
    let request = serde_json::json!({ "sessionId": session_id });
    let reply = link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_MAINTENANCE_BEGIN,
        &serde_json::to_vec(&request).map_err(|error| error.to_string())?,
    )?;
    let reply: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    reply
        .get("token")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| "maintenance begin reply is invalid: no token".to_owned())
}

/// Reads the window's abort flag (the dsh `agentSignal.aborted` wire
/// face).
pub(super) fn maintenance_poll(
    link: &HostLink,
    session_id: &str,
    token: &str,
) -> Result<bool, String> {
    let request = serde_json::json!({ "sessionId": session_id, "token": token });
    let reply = link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_MAINTENANCE_POLL,
        &serde_json::to_vec(&request).map_err(|error| error.to_string())?,
    )?;
    let reply: Value = serde_json::from_slice(&reply).map_err(|error| error.to_string())?;
    reply
        .get("aborted")
        .and_then(Value::as_bool)
        .ok_or_else(|| "maintenance poll reply is invalid: no aborted flag".to_owned())
}

/// Closes the window (the dsh `finally` admission release; the loop
/// converges idle and replays a latched wake on its own side).
pub(super) fn maintenance_end(
    link: &HostLink,
    session_id: &str,
    token: &str,
) -> Result<(), String> {
    let request = serde_json::json!({ "sessionId": session_id, "token": token });
    link.require(
        fr_wire::services::agent::SERVICE_NAME,
        fr_wire::services::agent::METHOD_MAINTENANCE_END,
        &serde_json::to_vec(&request).map_err(|error| error.to_string())?,
    )?;
    Ok(())
}

/// The summarize hook's abort probe (the dsh `AbortSignal.any` leg): an
/// open manual window polls the maintenance face; an automatic compaction
/// polls the agent's queued-cancel marker so Esc/Ctrl+C aborts a long
/// pre-step summary instead of parking the driver until the LLM settles.
pub(super) struct WindowAbortProbe {
    pub(super) link: HostLink,
    pub(super) session_id: String,
    pub(super) window: Option<MaintenanceWindow>,
}

impl WindowAbortProbe {
    pub(super) fn poll(&self) -> bool {
        if let Some(window) = &self.window {
            // A poll refusal means the window no longer matches (an fr bug,
            // not a cancellation): the probe stays unraised and the failure
            // surfaces at the window close.
            return maintenance_poll(&self.link, &window.session_id, &window.token)
                .unwrap_or(false);
        }
        let request = serde_json::json!({ "sessionId": self.session_id });
        let Ok(bytes) = serde_json::to_vec(&request) else {
            return false;
        };
        let Ok(reply) = self.link.require(
            fr_wire::services::agent::SERVICE_NAME,
            fr_wire::services::agent::METHOD_STATUS,
            &bytes,
        ) else {
            return false;
        };
        let Ok(value) = serde_json::from_slice::<Value>(&reply) else {
            return false;
        };
        value
            .get("cancelPending")
            .and_then(Value::as_bool)
            .unwrap_or(false)
    }
}

/// The compact-now request mirror (the dsh
/// `compactNow(agent, signal, sourceCommandId?)` wire face: the signal
/// rides the caller's maintenance window, not the payload).
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CompactNowRequest {
    pub(super) session_id: String,
    #[serde(default)]
    pub(super) source_command_id: Option<String>,
}

/// Encodes one classified manual-compaction failure over the wire (the
/// dsh thrown `ManualCompactionError`; the llmError document precedent —
/// the caller parses the document out of the failed-status detail).
pub(super) fn manual_error_document(error: &ManualCompactionError) -> String {
    serde_json::json!({
        "manualCompactionError": {
            "code": error.code.as_str(),
            "message": error.message(),
        }
    })
    .to_string()
}

/// Serves the compact-now face (the dsh `compactNow`): opens the remote
/// maintenance window, transacts one useful standalone reduction, and
/// closes the window in a `finally` discipline. The classified failures
/// ride the [`manual_error_document`] face; any other diagnostic is a
/// transport failure.
///
/// # Errors
///
/// The busy document on admission refusal, the classified document for
/// the in-transaction manual failures, and the raw diagnostic for
/// unclassified failures. A window-close refusal (an fr bug that would
/// strand the idle admission) is logged to the warn sink instead of
/// replacing the settled compaction answer.
pub(super) fn serve_compact_now(state: &ShellState, payload: &[u8]) -> Result<Vec<u8>, String> {
    let request: CompactNowRequest = serde_json::from_slice(payload)
        .map_err(|error| format!("compact-now payload is invalid: {error}"))?;
    // The dsh admission: `runMaintenance` refuses synchronously off-idle,
    // and `compactNow` wraps every admission refusal in the busy error
    // verbatim (the loop face's rejection is the busy class by
    // construction; the raw diagnostic lands in the warn sink).
    let token = match maintenance_begin(&state.link, &request.session_id) {
        Ok(token) => token,
        Err(error) => {
            log_warn(
                state,
                &format!("manual compaction admission refused: {error}"),
            );
            return Err(manual_error_document(&ManualCompactionError::new(
                ManualCompactionErrorCode::Busy,
                "manual compaction requires an idle agent with no waking queued work",
            )));
        }
    };
    let window = WindowGuard::open(&state.link, request.session_id.clone(), token.clone());
    // The dsh job's entry `throwIfAborted`: a cancel racing the
    // admission classifies cancelled before any work starts.
    let mut outcome = if maintenance_poll(&state.link, &request.session_id, &token).unwrap_or(false)
    {
        Err(CompactionError::Manual(ManualCompactionError::new(
            ManualCompactionErrorCode::Cancelled,
            "manual compaction was cancelled",
        )))
    } else {
        run_manual_compaction(state, &request, window.window())
    };
    // The dsh catch's arbitration: an agent-side abort classifies
    // cancelled ahead of the raw failure (the poll is the wire face of
    // `agentSignal.aborted`; there is no separate caller signal to
    // disambiguate).
    if outcome.is_err()
        && maintenance_poll(&state.link, &request.session_id, &token).unwrap_or(false)
    {
        outcome = Err(CompactionError::Manual(ManualCompactionError::new(
            ManualCompactionErrorCode::Cancelled,
            "manual compaction was cancelled",
        )));
    }
    // The dsh `finally`: the window closes and the loop converges idle
    // regardless of the outcome. A close refusal is an fr bug that would
    // strand the idle admission, so it is reported loudly to the warn
    // sink — but it is logged, never returned in place of the compaction
    // result: the transaction already committed (or already classified
    // its own failure), and replacing that answer with a close error would
    // hide both the committed summary and the real failure class (P2-6).
    // The guard's `Drop` covers the unwind paths (a panic in the
    // transaction) with the same sink.
    if let Err(error) = window.close() {
        log_warn(
            state,
            &format!(
                "manual compaction maintenance window close failed after the transaction settled: {error}"
            ),
        );
    }
    match outcome {
        Ok(result) => serde_json::to_vec(&serde_json::json!({ "result": result }))
            .map_err(|error| format!("compact-now reply encode failed: {error}")),
        Err(CompactionError::Manual(manual)) => Err(manual_error_document(&manual)),
        Err(CompactionError::Failure(failure)) => Err(failure.message().to_owned()),
    }
}

/// Runs the manual transaction (the dsh `compactNow` job body): one
/// useful standalone reduction over the wire seams — no threshold math,
/// no prune pass, no capacity lookup (the dsh job body's exact seam set:
/// meter, summarize with the window's abort poll, recover).
pub(super) fn run_manual_compaction(
    state: &ShellState,
    request: &CompactNowRequest,
    window: &MaintenanceWindow,
) -> Result<Option<crate::types::CompactionResult>, CompactionError> {
    let mut view = state
        .open_session(&request.session_id)
        .map_err(|error| CompactionError::Failure(CompactionFailure::Other(error)))?;
    let meter = RemoteMeter {
        link: state.link,
        session_id: request.session_id.clone(),
        include_nodes: true,
    };
    let summarize = SummarizeHook::capture(
        state.link,
        &state.config,
        &view,
        &request.session_id,
        Some(window.clone()),
    );
    let recover = RecoverHook {
        session_id: request.session_id.clone(),
        relay: &state.relay,
    };
    let flush_session = request.session_id.clone();
    let link = state.link;
    let file_text = |reference: &fr_wire::content::FileAttachmentRef| {
        super::event_service::file_request_text(state.link, reference)
    };
    let mut deps = RegionDeps {
        meter: &meter,
        summarize: &mut |input| summarize.run(input),
        recover: &mut |failure, seqs, view| recover.run(failure, seqs, view),
        file_text: &file_text,
    };
    let mut flush = move || {
        let payload = serde_json::json!({ "id": flush_session });
        let reply = link.require(
            fr_wire::services::session_persistence::SERVICE_NAME,
            fr_wire::services::session_persistence::METHOD_SESSION_FLUSH,
            &serde_json::to_vec(&payload).map_err(|error| error.to_string())?,
        )?;
        serde_json::from_slice::<Value>(&reply)
            .map(|_| ())
            .map_err(|error| format!("flush reply decode: {error}"))
    };
    compact_now(
        &mut view,
        &mut deps,
        &state.config,
        request.source_command_id.clone(),
        Some(&mut flush),
    )
}

/// The JS-Number-parity millisecond clock (the dsh `Date.now()`).
#[must_use]
#[expect(
    clippy::cast_possible_truncation,
    reason = "millisecond wall clocks fit the u64 window exactly"
)]
pub(super) fn now_ms() -> u64 {
    let elapsed = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .unwrap_or_default();
    elapsed.as_millis() as u64
}

/// The sweep cutoff at the signed width the cleanup walk prices.
#[must_use]
#[expect(
    clippy::cast_possible_wrap,
    reason = "the millisecond cutoff stays far below i64::MAX"
)]
pub(super) const fn signed_cutoff(cutoff: u64) -> i64 {
    cutoff as i64
}
