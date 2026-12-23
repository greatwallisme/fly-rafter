// Rust guideline compliant 2026-12-23
//! The generic `tui-view` host: surface registration, active-session
//! routing, frame pulling, and endpoint dispatch. No domain types live here.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use fr_host_link::HostLink;
use fr_wire::services::tui_view::{
    CloseRequest, FrameReply, FrameRequest, Key, MAX_FRAME_LINES, MAX_LINE_SPANS, METHOD_CLOSE,
    METHOD_DESCRIBE, METHOD_OPEN, METHOD_REGISTER, METHOD_UNREGISTER, Mouse, OpenRequest,
    Registration, SERVICE_NAME as VIEW_SERVICE, ViewReply,
};
use serde_json::{Value, json};

/// One registered surface and its owning activation.
#[derive(Debug, Clone)]
pub struct RegisteredView {
    /// The registration token.
    pub token: u64,
    /// The owning activation, when the host exposes one.
    pub owner: Option<u64>,
    /// The surface descriptor.
    pub registration: Registration,
}

/// The single open surface.
#[derive(Debug, Clone)]
pub struct ActiveView {
    /// The registration token.
    pub token: u64,
    /// The registered surface id.
    pub surface: String,
    /// The owning session.
    pub session_id: String,
    /// The latest host-rendered frame, when any.
    pub frame: Option<FrameReply>,
}

/// The shared host state.
#[derive(Debug, Default)]
pub struct TuiViewHost {
    next_token: u64,
    registrations: BTreeMap<u64, RegisteredView>,
    active: Option<ActiveView>,
}

/// What one frame pull changed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FrameOutcome {
    /// The surface returned a new frame.
    Changed,
    /// The cached frame is still current.
    Unchanged,
    /// No surface is open.
    Inactive,
}

impl TuiViewHost {
    /// Registers one surface. A same-id registration is only replaceable
    /// by the activation that owns it; another owner is refused instead of
    /// silently hijacking the surface id.
    ///
    /// # Errors
    ///
    /// The descriptor validation or ownership refusal text.
    pub fn register(
        &mut self,
        owner: Option<u64>,
        registration: Registration,
    ) -> Result<u64, String> {
        if registration.id.trim().is_empty() {
            return Err("tui-view registration requires an id".to_owned());
        }
        for endpoint in [&registration.frame, &registration.key, &registration.mouse] {
            if endpoint.service.trim().is_empty() {
                return Err(format!(
                    "tui-view surface {} has an empty endpoint service",
                    registration.id
                ));
            }
        }
        if let Some(existing) = self
            .registrations
            .values()
            .find(|entry| entry.registration.id == registration.id)
            && existing.owner != owner
        {
            return Err(format!(
                "tui-view surface {} is already registered by another activation",
                registration.id
            ));
        }
        self.registrations
            .retain(|_, entry| entry.registration.id != registration.id);
        if self
            .active
            .as_ref()
            .is_some_and(|active| active.surface == registration.id)
        {
            self.active = None;
        }
        let token = self.next_token.saturating_add(1);
        self.next_token = token;
        self.registrations.insert(
            token,
            RegisteredView {
                token,
                owner,
                registration,
            },
        );
        Ok(token)
    }

    /// Removes one registration by token; only the owning activation (or an
    /// unknown caller/owner pair used by tests) may remove it.
    pub fn unregister(
        &mut self,
        token: u64,
        caller: Option<u64>,
    ) -> (bool, Option<(Registration, ActiveView)>) {
        let owned = self
            .registrations
            .get(&token)
            .is_some_and(|entry| entry.owner == caller);
        if !owned {
            return (false, None);
        }
        let mut removed = self.registrations.remove(&token);
        let active = if self
            .active
            .as_ref()
            .is_some_and(|active| active.token == token)
        {
            self.active.take()
        } else {
            None
        };
        let was_removed = removed.is_some();
        let closed = removed
            .take()
            .and_then(|entry| active.map(|active| (entry.registration, active)));
        (was_removed, closed)
    }

    /// Opens one top-level surface for a session on behalf of its owner.
    ///
    /// # Errors
    ///
    /// The validation, missing-surface, or ownership refusal text.
    pub fn open(
        &mut self,
        surface: &str,
        session_id: &str,
        caller: Option<u64>,
    ) -> Result<Option<ActiveView>, String> {
        if surface.trim().is_empty() || session_id.trim().is_empty() {
            return Err("tui-view open requires surface and sessionId".to_owned());
        }
        let Some(entry) = self
            .registrations
            .values()
            .find(|entry| entry.registration.id == surface)
            .cloned()
        else {
            return Err(format!("tui-view surface {surface} is not registered"));
        };
        if entry.owner != caller {
            return Err(format!(
                "tui-view surface {surface} is owned by another activation"
            ));
        }
        let previous = self.active.replace(ActiveView {
            token: entry.token,
            surface: surface.to_owned(),
            session_id: session_id.to_owned(),
            frame: None,
        });
        Ok(previous)
    }

    /// Closes the active surface when the optional guards match.
    pub fn close(&mut self, surface: Option<&str>, session_id: Option<&str>) -> Option<ActiveView> {
        let matches = self.active.as_ref().is_some_and(|active| {
            surface.is_none_or(|value| active.surface == value)
                && session_id.is_none_or(|value| active.session_id == value)
        });
        if matches { self.active.take() } else { None }
    }

    /// Removes registrations whose owner activation died and clears an
    /// active surface owned by a dead activation.
    pub fn prune(&mut self, link: &HostLink) {
        let dead: Vec<u64> = self
            .registrations
            .iter()
            .filter(|(_, entry)| {
                entry
                    .owner
                    .is_some_and(|owner| link.activation_alive(owner) == Some(false))
            })
            .map(|(token, _)| *token)
            .collect();
        for token in dead {
            self.registrations.remove(&token);
        }
        if self
            .active
            .as_ref()
            .is_some_and(|active| !self.registrations.contains_key(&active.token))
        {
            self.active = None;
        }
    }

    /// The currently active surface metadata, when open.
    #[must_use]
    pub const fn active(&self) -> Option<&ActiveView> {
        self.active.as_ref()
    }

    /// The active registered surface pair (registration + session).
    #[must_use]
    pub fn active_registration(&self) -> Option<(RegisteredView, String)> {
        let active = self.active.as_ref()?;
        let entry = self.registrations.get(&active.token)?.clone();
        Some((entry, active.session_id.clone()))
    }

    /// Stores one frame when it still belongs to the active surface.
    pub fn store_frame(&mut self, token: u64, session_id: &str, frame: FrameReply) {
        if let Some(active) = self.active.as_mut()
            && active.token == token
            && active.session_id == session_id
        {
            active.frame = Some(frame);
        }
    }

    /// The cached frame for the active surface.
    #[must_use]
    pub fn cached_frame(&self) -> Option<&FrameReply> {
        self.active.as_ref()?.frame.as_ref()
    }
}

/// Serves one `tui-view` service method and reports whether active state
/// changed (so the UI loop can repaint).
///
/// # Errors
///
/// The decode, validation, or transport refusal text.
pub fn serve(
    host: &Arc<Mutex<TuiViewHost>>,
    link: &HostLink,
    method: u32,
    payload: &[u8],
) -> Result<(Vec<u8>, bool), String> {
    let request: Value = if payload.is_empty() {
        json!({})
    } else {
        serde_json::from_slice(payload)
            .map_err(|error| format!("tui-view payload must be JSON: {error}"))?
    };
    let reply = match method {
        METHOD_DESCRIBE => (
            json!({
                "name": "fr-tui",
                "service": VIEW_SERVICE,
                "abiVersion": dougong_abi::ABI_VERSION,
            }),
            false,
        ),
        METHOD_REGISTER => {
            let registration: Registration = serde_json::from_value(request)
                .map_err(|error| format!("tui-view register decode failed: {error}"))?;
            let token = host
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .register(link.caller_activation(), registration)?;
            (json!({ "token": token }), true)
        }
        METHOD_UNREGISTER => {
            let token = request
                .get("token")
                .and_then(Value::as_u64)
                .ok_or_else(|| "tui-view unregister requires token".to_owned())?;
            let (removed, closed) = host
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .unregister(token, link.caller_activation());
            if let Some((registration, active)) = closed
                && let Some(close) = registration.close
            {
                notify_close(link, &close, &active.session_id, "unregistered");
            }
            (json!({ "removed": removed }), removed)
        }
        METHOD_OPEN => {
            let open: OpenRequest = serde_json::from_value(request)
                .map_err(|error| format!("tui-view open decode failed: {error}"))?;
            let previous = {
                let mut guard = host
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                guard.prune(link);
                guard.open(&open.surface, &open.session_id, link.caller_activation())?
            };
            if let Some(previous) = previous {
                close_previous(host, link, &previous, "replaced");
            }
            (json!({ "opened": true }), true)
        }
        METHOD_CLOSE => {
            let close: CloseRequest = serde_json::from_value(request)
                .map_err(|error| format!("tui-view close decode failed: {error}"))?;
            let (closed, endpoint) = {
                let mut guard = host
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let closed = guard.close(close.surface.as_deref(), close.session_id.as_deref());
                let endpoint = closed.as_ref().and_then(|active| {
                    guard
                        .registrations
                        .get(&active.token)
                        .and_then(|entry| entry.registration.close.clone())
                });
                drop(guard);
                (closed, endpoint)
            };
            let changed = closed.is_some();
            if let (Some(active), Some(endpoint)) = (closed, endpoint) {
                notify_close(link, &endpoint, &active.session_id, "closed");
            }
            (json!({ "closed": changed }), changed)
        }
        other => return Err(format!("unknown tui-view method {other}")),
    };
    serde_json::to_vec(&reply.0)
        .map(|bytes| (bytes, reply.1))
        .map_err(|error| format!("tui-view reply encode failed: {error}"))
}

fn close_previous(
    host: &Arc<Mutex<TuiViewHost>>,
    link: &HostLink,
    previous: &ActiveView,
    reason: &str,
) {
    let close = {
        let guard = host
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .registrations
            .get(&previous.token)
            .and_then(|entry| entry.registration.close.clone())
    };
    if let Some(close) = close {
        notify_close(link, &close, &previous.session_id, reason);
    }
}

fn notify_close(
    link: &HostLink,
    endpoint: &fr_wire::services::tui_view::Endpoint,
    session_id: &str,
    reason: &str,
) {
    let payload = serde_json::to_vec(&json!({
        "sessionId": session_id,
        "reason": reason,
    }))
    .unwrap_or_default();
    let _ = link.require(&endpoint.service, endpoint.method, &payload);
}

/// Clears the active surface without calling its close endpoint (used when
/// the surface's own endpoint failed and the host must escape it).
pub fn abort_active(shared: &Option<Arc<Mutex<TuiViewHost>>>) -> bool {
    let Some(shared) = shared else {
        return false;
    };
    shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .active
        .take()
        .is_some()
}

/// Whether any surface is currently active.
#[must_use]
pub fn is_active(shared: &Option<Arc<Mutex<TuiViewHost>>>) -> bool {
    let Some(shared) = shared else {
        return false;
    };
    shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
        .active()
        .is_some()
}

/// Closes the active surface through its optional close endpoint and clears
/// host state (host-initiated close: session switch, teardown, expiry).
pub fn close_active(
    shared: &Option<Arc<Mutex<TuiViewHost>>>,
    link: &HostLink,
    reason: &str,
) -> bool {
    let Some(shared) = shared else {
        return false;
    };
    let active = {
        let mut guard = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.prune(link);
        guard.active.take()
    };
    let Some(active) = active else {
        return false;
    };
    let close = {
        let guard = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard
            .registrations
            .get(&active.token)
            .and_then(|entry| entry.registration.close.clone())
    };
    if let Some(close) = close {
        notify_close(link, &close, &active.session_id, reason);
    }
    true
}

/// Closes the active surface when its session no longer matches the current
/// session (session switch / clear / resume).
pub fn close_if_session_mismatch(
    shared: &Option<Arc<Mutex<TuiViewHost>>>,
    link: &HostLink,
    current_session: &str,
) -> bool {
    let mismatch = {
        let Some(shared) = shared else {
            return false;
        };
        let mut guard = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.prune(link);
        guard
            .active()
            .is_some_and(|active| active.session_id != current_session)
    };
    if mismatch {
        close_active(shared, link, "session-switch")
    } else {
        false
    }
}

/// Pulls one frame from the active surface, rate-bounded by the caller.
///
/// # Errors
///
/// The endpoint transport failure or malformed reply.
pub fn pull_frame(
    shared: &Option<Arc<Mutex<TuiViewHost>>>,
    link: &HostLink,
    width: u16,
    height: u16,
    now_ms: i64,
) -> Result<FrameOutcome, String> {
    let Some(shared) = shared else {
        return Ok(FrameOutcome::Inactive);
    };
    let (token, session_id, endpoint, revision) = {
        let mut guard = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        guard.prune(link);
        let Some(active) = guard.active() else {
            return Ok(FrameOutcome::Inactive);
        };
        let Some(entry) = guard.registrations.get(&active.token) else {
            return Ok(FrameOutcome::Inactive);
        };
        let value = (
            active.token,
            active.session_id.clone(),
            entry.registration.frame.clone(),
            active.frame.as_ref().map(|frame| frame.revision),
        );
        drop(guard);
        value
    };
    let request = FrameRequest {
        session_id: session_id.clone(),
        width,
        height,
        now_ms,
        revision,
    };
    let bytes = serde_json::to_vec(&request)
        .map_err(|error| format!("tui-view frame request encode failed: {error}"))?;
    let reply = link
        .require(&endpoint.service, endpoint.method, &bytes)
        .map_err(|error| format!("tui-view frame failed: {error}"))?;
    let mut frame: FrameReply = serde_json::from_slice(&reply)
        .map_err(|error| format!("tui-view frame reply decode failed: {error}"))?;
    frame.lines.truncate(MAX_FRAME_LINES);
    for line in &mut frame.lines {
        line.spans.truncate(MAX_LINE_SPANS);
    }
    let mut guard = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    let Some(active) = guard.active() else {
        return Ok(FrameOutcome::Inactive);
    };
    if active.token != token || active.session_id != session_id {
        return Ok(FrameOutcome::Inactive);
    }
    if frame.unchanged {
        if let Some(active) = guard.active_mut()
            && let Some(cached) = active.frame.as_mut()
        {
            cached.revision = frame.revision;
        }
        drop(guard);
        return Ok(FrameOutcome::Unchanged);
    }
    guard.store_frame(token, &session_id, frame);
    drop(guard);
    Ok(FrameOutcome::Changed)
}

impl TuiViewHost {
    const fn active_mut(&mut self) -> Option<&mut ActiveView> {
        self.active.as_mut()
    }
}

/// Dispatches one key to the active surface.
///
/// # Errors
///
/// The endpoint transport or reply decode failure.
pub fn dispatch_key(
    shared: &Option<Arc<Mutex<TuiViewHost>>>,
    link: &HostLink,
    key: &Key,
) -> Result<Option<ViewReply>, String> {
    let Some(shared) = shared else {
        return Ok(None);
    };
    let Some((token, session_id, endpoint)) =
        active_endpoint(shared, link, |entry| entry.registration.key.clone())
    else {
        return Ok(None);
    };
    let bytes = serde_json::to_vec(&json!({ "sessionId": session_id, "key": key }))
        .map_err(|error| format!("tui-view key request encode failed: {error}"))?;
    let reply = link
        .require(&endpoint.service, endpoint.method, &bytes)
        .map_err(|error| format!("tui-view key failed: {error}"))?;
    let reply: ViewReply = serde_json::from_slice(&reply)
        .map_err(|error| format!("tui-view key reply decode failed: {error}"))?;
    if reply.close {
        let mut guard = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard
            .active()
            .is_some_and(|active| active.token == token && active.session_id == session_id)
        {
            guard.active = None;
        }
    }
    Ok(Some(reply))
}

/// Dispatches one mouse event to the active surface.
///
/// # Errors
///
/// The endpoint transport or reply decode failure.
pub fn dispatch_mouse(
    shared: &Option<Arc<Mutex<TuiViewHost>>>,
    link: &HostLink,
    mouse: &Mouse,
) -> Result<Option<ViewReply>, String> {
    let Some(shared) = shared else {
        return Ok(None);
    };
    let Some((token, session_id, endpoint)) =
        active_endpoint(shared, link, |entry| entry.registration.mouse.clone())
    else {
        return Ok(None);
    };
    let bytes = serde_json::to_vec(&json!({ "sessionId": session_id, "mouse": mouse }))
        .map_err(|error| format!("tui-view mouse request encode failed: {error}"))?;
    let reply = link
        .require(&endpoint.service, endpoint.method, &bytes)
        .map_err(|error| format!("tui-view mouse failed: {error}"))?;
    let reply: ViewReply = serde_json::from_slice(&reply)
        .map_err(|error| format!("tui-view mouse reply decode failed: {error}"))?;
    if reply.close {
        let mut guard = shared
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if guard
            .active()
            .is_some_and(|active| active.token == token && active.session_id == session_id)
        {
            guard.active = None;
        }
    }
    Ok(Some(reply))
}

fn active_endpoint(
    shared: &Arc<Mutex<TuiViewHost>>,
    link: &HostLink,
    select: impl FnOnce(&RegisteredView) -> fr_wire::services::tui_view::Endpoint,
) -> Option<(u64, String, fr_wire::services::tui_view::Endpoint)> {
    let mut guard = shared
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    guard.prune(link);
    let active = guard.active()?.clone();
    let entry = guard.registrations.get(&active.token)?;
    let endpoint = select(entry);
    let value = (active.token, active.session_id, endpoint);
    drop(guard);
    Some(value)
}

/// Converts one terminal key into the generic wire key.
#[must_use]
pub fn wire_key(key: &crossterm::event::KeyEvent) -> Key {
    use crossterm::event::KeyCode;
    let code = match key.code {
        KeyCode::Char(_) => "char",
        KeyCode::Esc => "esc",
        KeyCode::Enter => "enter",
        KeyCode::Tab => "tab",
        KeyCode::BackTab => "backtab",
        KeyCode::Up => "up",
        KeyCode::Down => "down",
        KeyCode::Left => "left",
        KeyCode::Right => "right",
        KeyCode::PageUp => "page-up",
        KeyCode::PageDown => "page-down",
        KeyCode::Home => "home",
        KeyCode::End => "end",
        KeyCode::Backspace => "backspace",
        KeyCode::Delete => "delete",
        _ => "other",
    };
    Key {
        code: code.to_owned(),
        ch: match key.code {
            KeyCode::Char(ch) => Some(ch.to_string()),
            _ => None,
        },
        ctrl: key
            .modifiers
            .contains(crossterm::event::KeyModifiers::CONTROL),
        alt: key.modifiers.contains(crossterm::event::KeyModifiers::ALT),
        shift: key
            .modifiers
            .contains(crossterm::event::KeyModifiers::SHIFT),
    }
}

/// Converts one terminal mouse event into the generic wire mouse.
#[must_use]
pub fn wire_mouse(mouse: &crossterm::event::MouseEvent) -> Mouse {
    use crossterm::event::MouseEventKind;
    let (kind, button) = match mouse.kind {
        MouseEventKind::ScrollUp => ("scroll-up", None),
        MouseEventKind::ScrollDown => ("scroll-down", None),
        MouseEventKind::Down(button) => ("click", Some(button_name(button))),
        MouseEventKind::Drag(button) => ("drag", Some(button_name(button))),
        MouseEventKind::Moved => ("move", None),
        _ => ("other", None),
    };
    Mouse {
        kind: kind.to_owned(),
        column: mouse.column,
        row: mouse.row,
        button: button.map(str::to_owned),
    }
}

const fn button_name(button: crossterm::event::MouseButton) -> &'static str {
    use crossterm::event::MouseButton;
    match button {
        MouseButton::Left => "left",
        MouseButton::Right => "right",
        MouseButton::Middle => "middle",
    }
}

/// The frame pull cadence while a surface is open (5 Hz).
pub const FRAME_INTERVAL: Duration = Duration::from_millis(200);
