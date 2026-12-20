//! Log-backed session title service core (the dsh
//! `session-title/src/index.ts` `SessionTitleService` 1:1).
//!
//! Owns the deterministic fallback, the normalization caps, the
//! single-slot provider registration, rename pinning, refresh unpinning,
//! and the supersession concurrency ledger. The dsh service rides the
//! cordis context directly; the fr carrier is one caller-implemented seam
//! set plus the shell's thread discipline: event jobs marshal to one
//! service worker (the on-event fast path never requires), each provider
//! generation runs on its own plugin-owned thread, and commit-time
//! revalidation carries the dsh `AbortController`/`assertCurrent`
//! semantics across the wire boundary (supersession cancels the active
//! work through the provider's cancel face and the four-fold check
//! refuses stale completions).

use std::collections::{HashMap, HashSet};
use std::sync::mpsc::{self, Sender};
use std::sync::{Arc, Mutex};
use std::thread::JoinHandle;

use serde_json::Value;

use crate::normalize::{fallback_session_title, normalize_session_title};
use crate::types::{ModelIdentity, TitleInputState, TitleSnapshot, TitleSource, UserMessage};

/// Automatic generation cadence owned by a registered provider (the dsh
/// `SessionTitleAutomaticMode`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Automatic {
    /// New human prompts start automatic generation on the first prompt
    /// only.
    FirstPrompt,
    /// Every eligible human prompt starts a revision (the dsh
    /// experimental all-prompts cadence).
    AllPrompts,
}

/// One registered provider endpoint reference (the answerer
/// `{service, method}` precedent) plus the early-abort face.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ProviderEndpoint {
    /// The provider plugin's provided service name.
    pub service: String,
    /// The generate selector.
    pub method: u32,
    /// The cancel selector (the dsh signal-composition carrier).
    pub cancel_method: u32,
}

/// One exact provider registration generation (the dsh
/// `ProviderRegistration`).
#[derive(Debug, Clone)]
pub struct Registration {
    /// Monotonic registration generation guarding late results.
    pub generation: u64,
    /// Stable provider id recorded with the title.
    pub id: String,
    /// Automatic cadence.
    pub automatic: Automatic,
    /// The provider's endpoint triple.
    pub endpoint: ProviderEndpoint,
    /// Whether disposal has started (late results never commit).
    pub closing: bool,
}

/// Automatic work waiting for the matching main-request header (the dsh
/// `PendingAutomaticWork`).
#[derive(Debug, Clone)]
struct Pending {
    registration_generation: u64,
    revision: u64,
    through_seq: u64,
}

/// Provider call currently allowed to commit for one session (the dsh
/// `ActiveProviderWork`; cancellation rides the provider cancel face).
#[derive(Debug, Clone)]
struct Active {
    registration_generation: u64,
    revision: u64,
    through_seq: u64,
    /// The service-issued work id the provider cancel face takes.
    work_id: u64,
}

/// Mutable concurrency state scoped to one live session (the dsh
/// `SessionTitleWorkState`).
#[derive(Default)]
struct SessionWork {
    revision: u64,
    pending: Option<Pending>,
    active: Option<Active>,
    fallback_in_flight: bool,
}

/// Whole-service mutable state.
#[derive(Default)]
struct ServiceState {
    registration: Option<Registration>,
    next_registration_generation: u64,
    next_work_id: u64,
    live: HashSet<String>,
    work: HashMap<String, SessionWork>,
    disposed: bool,
}

/// Required deterministic fallback and accepted-title limits (the dsh
/// `Config` resolved).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ServiceConfig {
    /// Maximum whitespace-delimited words in the built-in fallback.
    pub fallback_max_words: i64,
    /// Maximum UTF-8 bytes in the built-in fallback.
    pub fallback_max_bytes: i64,
    /// Maximum UTF-8 bytes in any accepted title.
    pub max_title_bytes: i64,
}

/// Validate and resolve the required service limits (the dsh constructor
/// validation; diagnostics verbatim).
///
/// # Errors
///
/// Returns the dsh refusal for a non-object config, a non-positive
/// limit, or the cross-field overrun.
pub fn resolve_service_config(value: &Value) -> Result<ServiceConfig, String> {
    let Some(map) = value.as_object() else {
        return Err("session-title: configuration is required".to_owned());
    };
    let read_limit = |key: &str| -> Result<i64, String> {
        map.get(key)
            .and_then(Value::as_i64)
            .ok_or_else(|| format!("session-title: {key} must be a positive integer"))
    };
    let fallback_max_words = read_limit("fallback-max-words")?;
    let fallback_max_bytes = read_limit("fallback-max-bytes")?;
    let max_title_bytes = read_limit("max-title-bytes")?;
    for (name, value) in [
        ("fallbackMaxWords", fallback_max_words),
        ("fallbackMaxBytes", fallback_max_bytes),
        ("maxTitleBytes", max_title_bytes),
    ] {
        if value <= 0 {
            return Err(format!("session-title: {name} must be a positive integer"));
        }
    }
    if fallback_max_bytes > max_title_bytes {
        return Err("session-title: fallbackMaxBytes must not exceed maxTitleBytes".to_owned());
    }
    Ok(ServiceConfig {
        fallback_max_words,
        fallback_max_bytes,
        max_title_bytes,
    })
}

/// The host seams one title service consumes. Blocking calls never hold a
/// service-internal lock.
pub trait TitleSeams: Send + Sync + 'static {
    /// Appends one typed durable event to one session log.
    ///
    /// # Errors
    ///
    /// Returns the persistence diagnostic verbatim.
    fn append_event(&self, session: &str, event_type: &str, data: Value) -> Result<(), String>;

    /// Reads one session's full event slice with its logical header (the
    /// dsh `session.snapshotEvents()` plus the live header the fork gate
    /// reads `parentSession` from).
    ///
    /// # Errors
    ///
    /// Returns the persistence diagnostic verbatim.
    fn read_events(&self, session: &str) -> Result<(Value, Vec<Value>), String>;

    /// Reads one live session's latest logged main-request route header
    /// (the dsh `session.requestHeader()`).
    ///
    /// # Errors
    ///
    /// Returns the persistence diagnostic verbatim.
    fn request_header(&self, session: &str) -> Result<Option<Value>, String>;

    /// Calls the registered provider's generate endpoint.
    ///
    /// # Errors
    ///
    /// Returns the provider diagnostic verbatim (transport failures
    /// included).
    fn provider_generate(
        &self,
        endpoint: &ProviderEndpoint,
        request: Value,
    ) -> Result<Value, String>;

    /// Calls the registered provider's cancel endpoint (the early-abort
    /// face; best-effort by contract).
    ///
    /// # Errors
    ///
    /// Returns the provider diagnostic verbatim.
    fn provider_cancel(&self, endpoint: &ProviderEndpoint, work_id: u64) -> Result<(), String>;
}

/// One event job marshalled to the service worker (the fast-path decode
/// output).
#[derive(Debug)]
pub enum EventJob {
    /// One session event landed.
    Event {
        /// The session the event belongs to.
        session: String,
        /// The raw event row.
        event: Value,
    },
    /// One live session was disposed.
    Disposed {
        /// The disposed session.
        session: String,
    },
}

/// One rename/refresh failure (the dsh thrown error split by blame).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TitleOpError {
    /// The input normalizes to empty (the dsh
    /// `SessionTitleInvalidError`; callers translate to `title-invalid`).
    InvalidTitle,
    /// Every other refusal (liveness, disposal, provider) with the dsh
    /// message verbatim.
    Failed(String),
}

/// Extract one eligible human text message from a session event row (the
/// dsh `sessionTitleUserMessageOf`).
#[must_use]
pub fn session_title_user_message_of(event: &Value) -> Option<UserMessage> {
    let kind = event.get("type").and_then(Value::as_str)?;
    if kind != "user/message" {
        return None;
    }
    let data = event.get("data")?;
    let source_kind = data.pointer("/source/kind").and_then(Value::as_str)?;
    if source_kind != "user" {
        return None;
    }
    let mut text = String::new();
    for block in data
        .get("content")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
    {
        if block.get("type").and_then(Value::as_str) == Some("text") {
            if !text.is_empty() {
                text.push('\n');
            }
            text.push_str(
                block
                    .get("text")
                    .and_then(Value::as_str)
                    .unwrap_or_default(),
            );
        }
    }
    let normalized = normalize_session_title(&text, i64::MAX).ok()?;
    if normalized.is_empty() {
        return None;
    }
    let seq = event.get("seq").and_then(Value::as_u64)?;
    Some(UserMessage { seq, text })
}

/// Fold the latest logged title without consulting mutable metadata (the
/// dsh `foldSessionTitle`): last `session/title` event wins.
#[must_use]
pub fn fold_session_title(events: &[Value]) -> Option<TitleSnapshot> {
    let event = events
        .iter()
        .rev()
        .find(|event| event.get("type").and_then(Value::as_str) == Some("session/title"))?;
    let data = event.get("data")?;
    Some(TitleSnapshot {
        title: data.get("title")?.as_str()?.to_owned(),
        message_seqs: data
            .get("messageSeqs")?
            .as_array()?
            .iter()
            .filter_map(Value::as_u64)
            .collect(),
        source: serde_json::from_value(data.get("source").cloned().unwrap_or(Value::Null)).ok()?,
        event_seq: event.get("seq").and_then(Value::as_u64)?,
        updated_at: event.get("time").and_then(Value::as_u64)?,
    })
}

/// Fold the bounded `titleInput` aggregate (the dsh `titleInput`
/// projection apply, v3): eligible messages accumulate `first`, `count`
/// and `lastSeq`.
#[must_use]
pub fn fold_title_input(events: &[Value]) -> TitleInputState {
    let mut state = TitleInputState::default();
    for event in events {
        let Some(message) = session_title_user_message_of(event) else {
            continue;
        };
        if state.first.is_none() {
            state.first = Some(message.clone());
        }
        state.count += 1;
        state.last_seq = Some(message.seq);
    }
    state
}

/// Collect eligible human text messages from a session log, in seq order,
/// bounded by the inclusive watermark (the dsh
/// `collectSessionTitleMessages`).
#[must_use]
pub fn collect_session_title_messages(events: &[Value], through_seq: u64) -> Vec<UserMessage> {
    let mut messages = Vec::new();
    for event in events {
        let Some(seq) = event.get("seq").and_then(Value::as_u64) else {
            continue;
        };
        if seq > through_seq {
            break;
        }
        if let Some(message) = session_title_user_message_of(event) {
            messages.push(message);
        }
    }
    messages
}

/// One provider generation running on its own plugin-owned thread.
struct GenerationHandle {
    work_id: u64,
    handle: JoinHandle<()>,
}

/// The log-backed title service (the dsh `SessionTitleService`).
pub struct TitleService<S: TitleSeams> {
    config: ServiceConfig,
    seams: Arc<S>,
    state: Mutex<ServiceState>,
    jobs: Mutex<Option<Sender<EventJob>>>,
    generations: Mutex<Vec<GenerationHandle>>,
    worker: Mutex<Option<JoinHandle<()>>>,
}

impl<S: TitleSeams> TitleService<S> {
    /// Builds the service over validated limits (the dsh constructor's
    /// config half).
    #[must_use]
    pub fn new(config: ServiceConfig, seams: Arc<S>) -> Self {
        Self {
            config,
            seams,
            state: Mutex::new(ServiceState::default()),
            jobs: Mutex::new(None),
            generations: Mutex::new(Vec::new()),
            worker: Mutex::new(None),
        }
    }

    /// Starts the service worker draining event jobs (the shell's
    /// activation tail; the dsh `ctx.on('session/event')` subscriptions
    /// marshal here).
    ///
    /// # Panics
    ///
    /// Panics when a service-internal lock is poisoned or the worker
    /// thread cannot spawn (the other shells' same-activation contract).
    pub fn start_worker(self: &Arc<Self>) {
        let (tx, rx) = mpsc::channel::<EventJob>();
        *self
            .jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(tx);
        let service = Arc::clone(self);
        let handle = std::thread::Builder::new()
            .name("session-title-worker".to_owned())
            .spawn(move || {
                for job in rx {
                    match job {
                        EventJob::Event { session, event } => {
                            service.on_session_event(&session, &event);
                        }
                        EventJob::Disposed { session } => {
                            service.on_session_disposed(&session);
                        }
                    }
                }
            })
            .expect("worker spawn");
        *self
            .worker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = Some(handle);
    }

    /// Marshals one event job to the worker (the shell's `on_event`
    /// fast-path arm).
    ///
    /// # Errors
    ///
    /// Returns a diagnostic when the worker channel is closed
    /// (post-teardown).
    ///
    /// # Panics
    ///
    /// Panics when the jobs lock is poisoned.
    pub fn enqueue(&self, job: EventJob) -> Result<(), String> {
        let sender = {
            let jobs = self
                .jobs
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            jobs.as_ref().cloned()
        };
        sender
            .ok_or_else(|| "session-title service disposed".to_owned())?
            .send(job)
            .map_err(|error| format!("session-title worker stopped: {error}"))
    }

    /// Tears the service down: pending work drops, active work cancels,
    /// and the worker plus every generation thread join before returning
    /// (the dsh `ctx.effect` disposal + the dylib teardown join
    /// discipline).
    ///
    /// # Panics
    ///
    /// Panics when a service-internal lock is poisoned.
    pub fn dispose(&self) {
        let cancel_targets: Vec<(String, u64, u64)> = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.disposed = true;
            let registration_generation = state
                .registration
                .take()
                .map_or(0, |registration| registration.generation);
            let mut targets = Vec::new();
            for (session, work) in &mut state.work {
                work.pending = None;
                if let Some(active) = work.active.take() {
                    targets.push((
                        session.clone(),
                        active.work_id,
                        active.registration_generation.max(registration_generation),
                    ));
                }
            }
            drop(state);
            targets
        };
        for (session, work_id, registration_generation) in cancel_targets {
            self.cancel_generation(&session, work_id, registration_generation);
        }
        *self
            .jobs
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner) = None;
        let worker = self
            .worker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .take();
        if let Some(worker) = worker {
            let _ = worker.join();
        }
        let handles: Vec<JoinHandle<()>> = self
            .generations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .drain(..)
            .map(|generation| generation.handle)
            .collect();
        for handle in handles {
            let _ = handle.join();
        }
    }

    /// The worker's event dispatch (the dsh `session/event` switch).
    fn on_session_event(self: &Arc<Self>, session: &str, event: &Value) {
        let kind = event
            .get("type")
            .and_then(Value::as_str)
            .unwrap_or_default();
        match kind {
            "user/message" => self.on_user_message(session, event),
            "request/header" => self.on_request_header(session, event),
            _ => {}
        }
    }

    /// The worker's disposal dispatch (the dsh `session/disposed`
    /// subscription).
    fn on_session_disposed(self: &Arc<Self>, session: &str) {
        let cancelled = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.live.remove(session);
            let cancelled = state
                .work
                .remove(session)
                .and_then(|work| work.active)
                .map(|active| (active.work_id, active.registration_generation));
            drop(state);
            cancelled.into_iter().collect::<Vec<_>>()
        };
        for (work_id, registration_generation) in cancelled {
            self.cancel_generation(session, work_id, registration_generation);
        }
    }

    /// Best-effort cancel of one active generation through the provider
    /// face of the matching registration generation.
    fn cancel_generation(&self, session: &str, work_id: u64, registration_generation: u64) {
        let endpoint = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state
                .registration
                .as_ref()
                .filter(|registration| registration.generation == registration_generation)
                .map(|registration| registration.endpoint.clone())
        };
        let Some(endpoint) = endpoint else {
            return;
        };
        let _ = session;
        let _ = self.seams.provider_cancel(&endpoint, work_id);
    }

    /// Schedules fallback creation and any provider cadence for one
    /// eligible event (the dsh `onUserMessage`).
    fn on_user_message(self: &Arc<Self>, session: &str, event: &Value) {
        let Some(message) = session_title_user_message_of(event) else {
            return;
        };
        let seq = message.seq;
        let registration = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.disposed {
                return;
            }
            state.registration.clone()
        };
        // A user rename pins the title: no automatic revision may override
        // it (the fold reads the log without the lock held).
        if self
            .fold_current(session)
            .is_some_and(|snapshot| snapshot.source == TitleSource::User)
        {
            self.ensure_fallback(session);
            return;
        }
        if let Some(registration) = registration
            && !registration.closing
        {
            let Ok((header, events)) = self.seams.read_events(session) else {
                return;
            };
            let forked = header
                .get("parentSession")
                .is_some_and(|parent| !parent.is_null());
            let input_count = fold_title_input(&events).count;
            let no_current = fold_session_title(&events).is_none();
            let should_schedule = registration.automatic == Automatic::AllPrompts
                || (!forked && input_count == 1 && no_current);
            if should_schedule {
                let mut state = self
                    .state
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                let work = state.work.entry(session.to_owned()).or_default();
                work.pending = None;
                work.active = None;
                work.revision += 1;
                let pending = Pending {
                    registration_generation: registration.generation,
                    revision: work.revision,
                    through_seq: seq,
                };
                work.pending = Some(pending);
                drop(state);
            }
        }
        self.ensure_fallback(session);
    }

    /// Starts pending automatic work only after its exact main-request
    /// route is logged (the dsh `onRequestHeader`).
    fn on_request_header(self: &Arc<Self>, session: &str, event: &Value) {
        let header_seq = event.get("seq").and_then(Value::as_u64);
        let route = event
            .pointer("/data/header/config")
            .map(|config| ModelIdentity {
                provider: config
                    .get("provider")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
                model: config
                    .get("model")
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_owned(),
            });
        let start = (|| -> Option<(Pending, ProviderEndpoint)> {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if state.disposed {
                return None;
            }
            let seq = header_seq?;
            let pending = {
                let work = state.work.get_mut(session)?;
                let pending = work.pending.clone()?;
                if pending.through_seq >= seq {
                    return None;
                }
                work.pending = None;
                pending
            };
            let registration = state.registration.as_ref()?;
            if registration.generation != pending.registration_generation || registration.closing {
                return None;
            }
            let endpoint = registration.endpoint.clone();
            drop(state);
            Some((pending, endpoint))
        })();
        let Some((pending, endpoint)) = start else {
            return;
        };
        self.start_generation(session, &pending, &endpoint, route.as_ref(), None);
    }

    /// Reads the log and folds the current title (lock-free host read).
    fn fold_current(&self, session: &str) -> Option<TitleSnapshot> {
        let (_, events) = self.seams.read_events(session).ok()?;
        fold_session_title(&events)
    }

    /// Creates the first deterministic fallback if the session still
    /// lacks a title (the dsh `ensureFallback`; the in-flight dedup keeps
    /// one append under concurrent callers, and derivation-to-append
    /// re-checks the fold so a raced acceptance never double-appends).
    fn ensure_fallback(&self, session: &str) -> Option<TitleSnapshot> {
        {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let early = state.disposed || !state.live.contains(session);
            drop(state);
            if early {
                return None;
            }
        }
        if let Some(current) = self.fold_current(session) {
            return Some(current);
        }
        let first = {
            let (_, events) = self.seams.read_events(session).ok()?;
            fold_title_input(&events).first?
        };
        {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let work = state.work.entry(session.to_owned()).or_default();
            let in_flight = work.fallback_in_flight;
            if !in_flight {
                work.fallback_in_flight = true;
            }
            drop(state);
            if in_flight {
                return None;
            }
        }
        let title = fallback_session_title(
            &first.text,
            self.config.fallback_max_words,
            self.config.fallback_max_bytes,
        )
        .ok()
        .unwrap_or_default();
        let result = if title.is_empty() {
            None
        } else if let Some(accepted) = self.fold_current(session) {
            Some(accepted)
        } else {
            let data = serde_json::json!({
                "title": title,
                "messageSeqs": [first.seq],
                "source": { "kind": "fallback" },
            });
            self.seams
                .append_event(session, "session/title", data)
                .ok()?;
            self.fold_current(session)
        };
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if let Some(work) = state.work.get_mut(session) {
            work.fallback_in_flight = false;
        }
        drop(state);
        result
    }

    /// Consumes one pending revision and schedules its provider call on
    /// a fresh thread (the dsh `startPending`/`startProvider` pair); the
    /// optional reply channel serves the synchronous refresh path.
    fn start_generation(
        self: &Arc<Self>,
        session: &str,
        pending: &Pending,
        endpoint: &ProviderEndpoint,
        route: Option<&ModelIdentity>,
        reply: Option<Sender<Result<Option<TitleSnapshot>, String>>>,
    ) {
        let start = (|| -> Option<u64> {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let registration = state.registration.as_ref()?;
            if registration.generation != pending.registration_generation || registration.closing {
                return None;
            }
            let work_id = state.next_work_id + 1;
            {
                let work = state.work.entry(session.to_owned()).or_default();
                if work.revision != pending.revision {
                    return None;
                }
                work.active = Some(Active {
                    registration_generation: pending.registration_generation,
                    revision: pending.revision,
                    through_seq: pending.through_seq,
                    work_id,
                });
            }
            drop(state);
            Some(work_id)
        })();
        let Some(start) = start else {
            return;
        };
        {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state.next_work_id = start;
        }
        let service = Arc::clone(self);
        let session = session.to_owned();
        let endpoint = endpoint.clone();
        let pending = pending.clone();
        let route_owned = route.cloned();
        let provider_id = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state
                .registration
                .as_ref()
                .map(|registration| registration.id.clone())
        };
        let handle = std::thread::Builder::new()
            .name(format!("session-title-gen-{start}"))
            .spawn(move || {
                let result = service.run_provider(
                    &session,
                    &pending,
                    &endpoint,
                    start,
                    pending.registration_generation,
                    provider_id.as_deref().unwrap_or_default(),
                    route_owned.as_ref(),
                );
                match reply {
                    Some(reply) => {
                        let _ = reply.send(result);
                    }
                    // The automatic paths warn on failure (the dsh
                    // automatic-generation warn; the refresh path
                    // propagates through its reply channel instead).
                    None => {
                        if let Err(error) = result {
                            eprintln!("fr: session-title: automatic generation failed: {error}");
                        }
                    }
                }
            })
            .expect("generation spawn");
        self.generations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(GenerationHandle {
                work_id: start,
                handle,
            });
    }

    /// The four-fold currency check (the dsh `assertCurrent`): provider
    /// generation, active slot, revision and liveness must all still
    /// match.
    fn assert_current(&self, session: &str, pending: &Pending, work_id: u64) -> Result<(), String> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let outcome = if state.disposed {
            Err("session-title service disposed".to_owned())
        } else {
            let generation_matches = state.registration.as_ref().is_some_and(|registration| {
                registration.generation == pending.registration_generation
            });
            let matches = generation_matches
                && state.work.get(session).is_some_and(|work| {
                    work.active.as_ref().is_some_and(|active| {
                        active.work_id == work_id && active.revision == pending.revision
                    }) && work.revision == pending.revision
                })
                && state.live.contains(session);
            if matches {
                Ok(())
            } else {
                Err("session title generation state changed without cancellation".to_owned())
            }
        };
        drop(state);
        outcome
    }

    /// Clears one active slot after its generation settles (the dsh
    /// `finally` cleanup).
    fn settle_active(&self, session: &str, work_id: u64) {
        {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            if let Some(work) = state.work.get_mut(session)
                && work
                    .active
                    .as_ref()
                    .is_some_and(|active| active.work_id == work_id)
            {
                work.active = None;
            }
        }
        self.generations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .retain(|handle| handle.work_id != work_id);
    }

    /// Executes and accepts one current provider revision (the dsh
    /// `runProvider`).
    #[allow(
        clippy::too_many_arguments,
        reason = "the dsh runProvider shape carries the full work identity"
    )]
    fn run_provider(
        &self,
        session: &str,
        pending: &Pending,
        endpoint: &ProviderEndpoint,
        work_id: u64,
        registration_generation: u64,
        provider_id: &str,
        route: Option<&ModelIdentity>,
    ) -> Result<Option<TitleSnapshot>, String> {
        let result = self.run_provider_inner(
            session,
            pending,
            endpoint,
            work_id,
            registration_generation,
            provider_id,
            route,
        );
        self.settle_active(session, work_id);
        result
    }

    /// The generation body: currency check, fallback ensure, message
    /// snapshot, provider call, currency check, result validation, and
    /// the accepted append. Operational failures surface verbatim; the
    /// automatic paths warn (the shell), refresh propagates.
    #[allow(
        clippy::too_many_arguments,
        reason = "the dsh runProvider shape carries the full work identity"
    )]
    fn run_provider_inner(
        &self,
        session: &str,
        pending: &Pending,
        endpoint: &ProviderEndpoint,
        work_id: u64,
        _registration_generation: u64,
        provider_id: &str,
        route: Option<&ModelIdentity>,
    ) -> Result<Option<TitleSnapshot>, String> {
        self.assert_current(session, pending, work_id)?;
        self.ensure_fallback(session);
        self.assert_current(session, pending, work_id)?;
        // One snapshot supplies both inputs: messages stop at the
        // scheduled watermark, while the current title is not bounded by
        // that watermark.
        let (_, events) = self.seams.read_events(session)?;
        let watermark = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let watermark = state
                .work
                .get(session)
                .and_then(|work| work.active.as_ref())
                .map_or(pending.through_seq, |active| active.through_seq);
            drop(state);
            watermark
        };
        let messages = collect_session_title_messages(&events, watermark);
        let current_title = fold_session_title(&events);
        self.assert_current(session, pending, work_id)?;
        let mut request = serde_json::json!({
            "workId": work_id,
            "sessionId": session,
            "messages": messages,
        });
        if let Some(route) = route {
            request["route"] = serde_json::json!(route);
        }
        if let Some(current) = &current_title {
            request["currentTitle"] = serde_json::json!(current);
        }
        let raw = self.seams.provider_generate(endpoint, request)?;
        self.assert_current(session, pending, work_id)?;
        let (title, message_seqs, model) =
            validate_provider_result(&raw, &messages, self.config.max_title_bytes)?;
        let mut source = serde_json::json!({
            "kind": "provider",
            "provider": provider_id,
        });
        if let Some(identity) = &model {
            source["model"] = serde_json::json!(identity);
        }
        let data = serde_json::json!({
            "title": title,
            "messageSeqs": message_seqs,
            "source": source,
        });
        self.seams.append_event(session, "session/title", data)?;
        Ok(self.fold_current(session))
    }

    /// Reads the latest folded title from one live or replayed session
    /// (the dsh `sessionTitle.get`).
    ///
    /// # Errors
    ///
    /// Returns the read diagnostic verbatim.
    pub fn get(&self, session: &str) -> Result<Option<TitleSnapshot>, String> {
        let (_, events) = self.seams.read_events(session)?;
        Ok(fold_session_title(&events))
    }

    /// Rejects work once the service has begun unloading or the session
    /// is not live (the dsh liveness gates of rename/refresh).
    fn assert_live(&self, session: &str) -> Result<(), TitleOpError> {
        let state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let outcome = if state.disposed {
            Err(TitleOpError::Failed(
                "session-title service disposed".to_owned(),
            ))
        } else if state.live.contains(session) {
            Ok(())
        } else {
            Err(TitleOpError::Failed(format!(
                "session \"{session}\" is not live in this store"
            )))
        };
        drop(state);
        outcome
    }

    /// Accepts an explicit user title (the dsh `sessionTitle.rename`):
    /// supersede in-flight work, append the pinning `user` event, and
    /// return the accepted snapshot.
    ///
    /// # Errors
    ///
    /// Returns [`TitleOpError::InvalidTitle`] when the input normalizes
    /// to empty, or [`TitleOpError::Failed`] for liveness and disposal
    /// refusals.
    pub fn rename(&self, session: &str, title: &str) -> Result<TitleSnapshot, TitleOpError> {
        self.assert_live(session)?;
        let normalized = normalize_session_title(title, self.config.max_title_bytes)
            .map_err(TitleOpError::Failed)?;
        if normalized.is_empty() {
            return Err(TitleOpError::InvalidTitle);
        }
        let cancel = self.supersede(session);
        for (work_id, registration_generation) in cancel {
            self.cancel_generation(session, work_id, registration_generation);
        }
        let data = serde_json::json!({
            "title": normalized,
            "messageSeqs": [],
            "source": { "kind": "user" },
        });
        self.seams
            .append_event(session, "session/title", data)
            .map_err(TitleOpError::Failed)?;
        self.get(session)
            .map_err(TitleOpError::Failed)?
            .ok_or_else(|| TitleOpError::Failed("renamed title failed to fold".to_owned()))
    }

    /// Explicitly retries the registered provider, or materializes the
    /// built-in fallback when no provider is registered (the dsh
    /// `sessionTitle.refresh`; the unpin path re-derives over a user pin
    /// synchronously — no await may separate derivation from append).
    ///
    /// # Errors
    ///
    /// Returns the dsh refusal for liveness and disposal failures; the
    /// provider path propagates its diagnostic verbatim.
    ///
    /// # Panics
    ///
    /// Panics when a service-internal lock is poisoned.
    pub fn refresh(self: &Arc<Self>, session: &str) -> Result<Option<TitleSnapshot>, TitleOpError> {
        self.assert_live(session)?;
        let registration = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            state
                .registration
                .clone()
                .filter(|registration| !registration.closing)
        };
        let Some(registration) = registration else {
            return self.refresh_fallback(session);
        };
        let input_last_seq = {
            let (_, events) = self
                .seams
                .read_events(session)
                .map_err(TitleOpError::Failed)?;
            fold_title_input(&events).last_seq
        };
        let Some(through_seq) = input_last_seq else {
            return Err(TitleOpError::Failed(
                "session-title: no eligible title input exists".to_owned(),
            ));
        };
        let cancel = self.supersede(session);
        for (work_id, registration_generation) in cancel {
            self.cancel_generation(session, work_id, registration_generation);
        }
        let route = self.logged_route(session).map_err(TitleOpError::Failed)?;
        let pending = {
            let mut state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            let revision = {
                let work = state.work.entry(session.to_owned()).or_default();
                work.revision
            };
            drop(state);
            Pending {
                registration_generation: registration.generation,
                revision,
                through_seq,
            }
        };
        let (tx, rx) = mpsc::channel();
        let endpoint = registration.endpoint;
        self.start_generation(session, &pending, &endpoint, route.as_ref(), Some(tx));
        rx.recv()
            .map_err(|error| TitleOpError::Failed(format!("session-title: {error}")))?
            .map_err(TitleOpError::Failed)
    }

    /// The provider-less refresh path (the dsh unpin half).
    fn refresh_fallback(
        self: &Arc<Self>,
        session: &str,
    ) -> Result<Option<TitleSnapshot>, TitleOpError> {
        let current = self.fold_current(session);
        if current.is_some_and(|snapshot| snapshot.source == TitleSource::User) {
            let (_, events) = self
                .seams
                .read_events(session)
                .map_err(TitleOpError::Failed)?;
            let Some(first) = fold_title_input(&events).first else {
                return Ok(None);
            };
            let title = fallback_session_title(
                &first.text,
                self.config.fallback_max_words,
                self.config.fallback_max_bytes,
            )
            .map_err(TitleOpError::Failed)?;
            if !title.is_empty() {
                let data = serde_json::json!({
                    "title": title,
                    "messageSeqs": [first.seq],
                    "source": { "kind": "fallback" },
                });
                self.seams
                    .append_event(session, "session/title", data)
                    .map_err(TitleOpError::Failed)?;
            }
            return self.get(session).map_err(TitleOpError::Failed);
        }
        Ok(self.ensure_fallback(session))
    }

    /// Reads the latest logged main-request route (the dsh
    /// `session.requestHeader()?.config` read on refresh).
    fn logged_route(&self, session: &str) -> Result<Option<ModelIdentity>, String> {
        let Some(config) = self.seams.request_header(session)? else {
            return Ok(None);
        };
        let provider = config.get("provider").and_then(Value::as_str);
        let model = config.get("model").and_then(Value::as_str);
        match (provider, model) {
            (Some(provider), Some(model)) if !provider.is_empty() && !model.is_empty() => {
                Ok(Some(ModelIdentity {
                    provider: provider.to_owned(),
                    model: model.to_owned(),
                }))
            }
            _ => Ok(None),
        }
    }

    /// Aborts older in-flight work and reserves the next session-local
    /// revision (the dsh `supersede` in-lock half); returns the cancel
    /// targets to fire after the lock drops.
    fn supersede(&self, session: &str) -> Vec<(u64, u64)> {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let work = state.work.entry(session.to_owned()).or_default();
        let mut targets = Vec::new();
        if let Some(active) = work.active.take() {
            targets.push((active.work_id, active.registration_generation));
        }
        work.pending = None;
        work.revision += 1;
        drop(state);
        targets
    }

    /// Registers the sole optional title provider (the dsh
    /// `sessionTitle.register`).
    ///
    /// # Errors
    ///
    /// Returns the dsh refusal for a malformed registration, a second
    /// registration before disposal starts, or a disposed service.
    ///
    /// # Panics
    ///
    /// Panics when the state lock is poisoned.
    pub fn register(
        &self,
        id: &str,
        automatic: &str,
        endpoint: ProviderEndpoint,
    ) -> Result<(), String> {
        let automatic = match automatic {
            "first-prompt" => Automatic::FirstPrompt,
            "all-prompts" => Automatic::AllPrompts,
            _ => return Err("session-title provider automatic mode is invalid".to_owned()),
        };
        if id.is_empty() {
            return Err("session-title provider id must be a non-empty string".to_owned());
        }
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        if state.disposed {
            return Err("session-title service disposed".to_owned());
        }
        if let Some(registered) = state
            .registration
            .as_ref()
            .filter(|registration| !registration.closing)
        {
            return Err(format!(
                "session-title provider \"{}\" is already registered",
                registered.id
            ));
        }
        state.next_registration_generation += 1;
        state.registration = Some(Registration {
            generation: state.next_registration_generation,
            id: id.to_owned(),
            automatic,
            endpoint,
            closing: false,
        });
        drop(state);
        Ok(())
    }

    /// Notes the live session set from the creation envelope (the shell's
    /// `session/created` arm; the fork gate reads `header.parentSession`
    /// off the log header at scheduling time).
    ///
    /// # Panics
    ///
    /// Panics when the state lock is poisoned.
    pub fn note_session_created(&self, session: &str) {
        let mut state = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        state.live.insert(session.to_owned());
    }

    /// Whether the service can still start or commit title work (the dsh
    /// `serviceActive`).
    ///
    /// # Panics
    ///
    /// Panics when the state lock is poisoned.
    #[must_use]
    pub fn is_active(&self) -> bool {
        !self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .disposed
    }
}

impl<S: TitleSeams> std::fmt::Debug for TitleService<S> {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The table sizes are the diagnostic surface for the retention
        // discipline (`live`/`work` shrink on `session/disposed`,
        // `generations` shrinks as workers settle): a Debug that only
        // printed the config left "how many sessions are still tracked"
        // invisible precisely when it mattered.
        let (live, work, disposed) = {
            let state = self
                .state
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            (state.live.len(), state.work.len(), state.disposed)
        };
        let generations = self
            .generations
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .len();
        let worker_running = self
            .worker
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .is_some();
        f.debug_struct("TitleService")
            .field("config", &self.config)
            .field("live", &live)
            .field("work", &work)
            .field("generations", &generations)
            .field("worker_running", &worker_running)
            .field("disposed", &disposed)
            .finish_non_exhaustive()
    }
}

/// Validates and normalizes provider output against the supplied message
/// snapshot (the dsh `validateResult`; diagnostics verbatim). The source
/// label rides the registration id and the model identity separately.
fn validate_provider_result(
    raw: &Value,
    messages: &[UserMessage],
    max_title_bytes: i64,
) -> Result<(String, Vec<u64>, Option<ModelIdentity>), String> {
    const SEQ_ERROR: &str =
        "session-title provider messageSeqs must be unique, ordered seqs from the request";
    let Some(map) = raw.as_object() else {
        return Err("session-title provider returned an invalid result".to_owned());
    };
    let title_raw = map
        .get("title")
        .and_then(Value::as_str)
        .ok_or_else(|| "session-title provider title must be a string".to_owned())?;
    let title = normalize_session_title(title_raw, max_title_bytes)?;
    if title.is_empty() {
        return Err("session-title provider returned an empty title".to_owned());
    }
    let seqs = map
        .get("messageSeqs")
        .and_then(Value::as_array)
        .filter(|seqs| !seqs.is_empty())
        .ok_or_else(|| {
            "session-title provider must identify at least one source message seq".to_owned()
        })?;
    let order: HashMap<u64, usize> = messages
        .iter()
        .enumerate()
        .map(|(index, message)| (message.seq, index))
        .collect();
    let mut message_seqs = Vec::with_capacity(seqs.len());
    let mut previous: Option<usize> = None;
    for seq in seqs {
        let seq = seq.as_u64().ok_or_else(|| SEQ_ERROR.to_owned())?;
        let index = order
            .get(&seq)
            .copied()
            .ok_or_else(|| SEQ_ERROR.to_owned())?;
        if previous.is_some_and(|previous| index <= previous) {
            return Err(SEQ_ERROR.to_owned());
        }
        message_seqs.push(seq);
        previous = Some(index);
    }
    let model = match map.get("model") {
        None | Some(Value::Null) => None,
        Some(model) => {
            let identity: ModelIdentity = serde_json::from_value(model.clone()).map_err(|_error| {
                "session-title provider result model must contain non-empty provider and model strings"
                    .to_owned()
            })?;
            if identity.provider.is_empty() || identity.model.is_empty() {
                return Err(
                    "session-title provider result model must contain non-empty provider and model strings"
                        .to_owned(),
                );
            }
            Some(identity)
        }
    };
    Ok((title, message_seqs, model))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::Receiver;
    use std::time::Duration;

    /// Upper bound for one deterministic wait (a stalled test means the
    /// worker never produced the expected seam call).
    const WAIT: Duration = Duration::from_secs(2);

    /// One session's persisted slice (the fake read seam's store).
    #[derive(Default)]
    struct StoredSession {
        header: Value,
        events: Vec<Value>,
    }

    /// The provider generation script one fake call consumes (taken so a
    /// replayed call trips the unexpected-generate refusal).
    enum GenerateScript {
        Immediate(Result<Value, String>),
        Gated {
            started: Sender<Value>,
            release: Receiver<Result<Value, String>>,
        },
    }

    /// The fake seam set: an in-memory store, signal channels for the
    /// append and cancel calls, and one scripted provider generation.
    struct FakeSeams {
        store: Mutex<HashMap<String, StoredSession>>,
        headers: Mutex<HashMap<String, Value>>,
        appends: Mutex<Vec<(String, String, Value)>>,
        append_signal: Mutex<Sender<(String, String)>>,
        requests: Mutex<Vec<Value>>,
        script: Mutex<GenerateScript>,
        cancels: Mutex<Vec<u64>>,
        cancel_signal: Mutex<Sender<()>>,
    }

    impl TitleSeams for FakeSeams {
        fn append_event(&self, session: &str, event_type: &str, data: Value) -> Result<(), String> {
            let mut store = self.store.lock().expect("store lock");
            let stored = store.entry(session.to_owned()).or_default();
            let seq = stored
                .events
                .iter()
                .filter_map(|event| event.get("seq").and_then(Value::as_u64))
                .max()
                .unwrap_or_default()
                + 1;
            stored.events.push(serde_json::json!({
                "type": event_type,
                "seq": seq,
                "time": 42,
                "data": data,
            }));
            drop(store);
            self.appends.lock().expect("appends lock").push((
                session.to_owned(),
                event_type.to_owned(),
                data,
            ));
            self.append_signal
                .lock()
                .expect("append signal lock")
                .send((session.to_owned(), event_type.to_owned()))
                .expect("append signal");
            Ok(())
        }

        fn read_events(&self, session: &str) -> Result<(Value, Vec<Value>), String> {
            let store = self.store.lock().expect("store lock");
            let stored = store
                .get(session)
                .ok_or_else(|| "no such session".to_owned())?;
            let cloned = (stored.header.clone(), stored.events.clone());
            drop(store);
            Ok(cloned)
        }

        fn request_header(&self, session: &str) -> Result<Option<Value>, String> {
            Ok(self
                .headers
                .lock()
                .expect("headers lock")
                .get(session)
                .cloned())
        }

        fn provider_generate(
            &self,
            _endpoint: &ProviderEndpoint,
            request: Value,
        ) -> Result<Value, String> {
            self.requests
                .lock()
                .expect("requests lock")
                .push(request.clone());
            let script = {
                let mut guard = self.script.lock().expect("script lock");
                std::mem::replace(
                    &mut *guard,
                    GenerateScript::Immediate(Err("unexpected generate".to_owned())),
                )
            };
            match script {
                GenerateScript::Immediate(result) => result,
                GenerateScript::Gated { started, release } => {
                    let _ = started.send(request);
                    release
                        .recv()
                        .unwrap_or_else(|_error| Err("release channel dropped".to_owned()))
                }
            }
        }

        fn provider_cancel(
            &self,
            _endpoint: &ProviderEndpoint,
            work_id: u64,
        ) -> Result<(), String> {
            self.cancels.lock().expect("cancels lock").push(work_id);
            self.cancel_signal
                .lock()
                .expect("cancel signal lock")
                .send(())
                .expect("cancel signal");
            Ok(())
        }
    }

    struct Harness {
        service: Arc<TitleService<FakeSeams>>,
        seams: Arc<FakeSeams>,
        appends: Receiver<(String, String)>,
        cancels: Receiver<()>,
    }

    fn endpoint() -> ProviderEndpoint {
        ProviderEndpoint {
            service: "provider".to_owned(),
            method: 1,
            cancel_method: 2,
        }
    }

    fn harness() -> Harness {
        let (append_tx, append_rx) = mpsc::channel();
        let (cancel_tx, cancel_rx) = mpsc::channel();
        let seams = Arc::new(FakeSeams {
            store: Mutex::new(HashMap::new()),
            headers: Mutex::new(HashMap::new()),
            appends: Mutex::new(Vec::new()),
            append_signal: Mutex::new(append_tx),
            requests: Mutex::new(Vec::new()),
            script: Mutex::new(GenerateScript::Immediate(Err(
                "unexpected generate".to_owned()
            ))),
            cancels: Mutex::new(Vec::new()),
            cancel_signal: Mutex::new(cancel_tx),
        });
        let config = ServiceConfig {
            fallback_max_words: 5,
            fallback_max_bytes: 40,
            max_title_bytes: 80,
        };
        let service = Arc::new(TitleService::new(config, Arc::clone(&seams)));
        service.start_worker();
        service.note_session_created("s1");
        service.note_session_created("s2");
        Harness {
            service,
            seams,
            appends: append_rx,
            cancels: cancel_rx,
        }
    }

    /// Mirrors the real order: the event is persisted first, then the
    /// service observes it through the worker.
    fn deliver(harness: &Harness, session: &str, event: Value) {
        harness
            .seams
            .store
            .lock()
            .expect("store lock")
            .entry(session.to_owned())
            .or_default()
            .events
            .push(event.clone());
        harness
            .service
            .enqueue(EventJob::Event {
                session: session.to_owned(),
                event,
            })
            .expect("enqueue");
    }

    /// One persisted eligible user message the worker observes.
    fn deliver_user_message(harness: &Harness, session: &str, seq: u64, text: &str) {
        deliver(harness, session, seeded_user_message(seq, text));
    }

    /// One persisted main-request header event the worker observes.
    fn deliver_header(harness: &Harness, session: &str, seq: u64, provider: &str, model: &str) {
        deliver(
            harness,
            session,
            serde_json::json!({
                "type": "request/header",
                "seq": seq,
                "time": 1,
                "data": { "header": { "config": { "provider": provider, "model": model } } },
            }),
        );
    }

    /// One eligible user message row (also the store seed shape).
    fn seeded_user_message(seq: u64, text: &str) -> Value {
        serde_json::json!({
            "type": "user/message",
            "seq": seq,
            "time": 1,
            "data": {
                "content": [{ "type": "text", "text": text }],
                "source": { "kind": "user" },
            },
        })
    }

    /// Replaces one session's whole persisted slice.
    fn seed_session(harness: &Harness, session: &str, header: Value, events: Vec<Value>) {
        harness
            .seams
            .store
            .lock()
            .expect("store lock")
            .insert(session.to_owned(), StoredSession { header, events });
    }

    /// Blocks until one append of `event_type` lands on `session`; any
    /// other landing fails loudly.
    fn wait_append(harness: &Harness, session: &str, event_type: &str) {
        let (landed_session, landed_type) =
            harness.appends.recv_timeout(WAIT).expect("append in time");
        assert_eq!(
            (landed_session.as_str(), landed_type.as_str()),
            (session, event_type),
            "unexpected append {landed_type} on {landed_session}"
        );
    }

    /// The worker processes jobs FIFO, so once the marker session's
    /// fallback lands, every earlier job has been fully processed.
    fn marker_processed(harness: &Harness) {
        deliver_user_message(harness, "s2", 1, "marker prompt");
        wait_append(harness, "s2", "session/title");
    }

    /// Installs the gated generation script; the started receiver hands
    /// the test each provider request, the release sender answers it.
    fn gate(harness: &Harness) -> (Receiver<Value>, Sender<Result<Value, String>>) {
        let (started_tx, started_rx) = mpsc::channel();
        let (release_tx, release_rx) = mpsc::channel();
        *harness.seams.script.lock().expect("script lock") = GenerateScript::Gated {
            started: started_tx,
            release: release_rx,
        };
        (started_rx, release_tx)
    }

    /// Runs `refresh` on a helper thread so the test can gate the
    /// generation script while the reply channel keeps it synchronous.
    fn refresh_async(
        harness: &Harness,
    ) -> std::thread::JoinHandle<Result<Option<TitleSnapshot>, TitleOpError>> {
        let service = Arc::clone(&harness.service);
        std::thread::spawn(move || service.refresh("s1"))
    }

    /// One valid provider result for the fixture messages.
    fn valid_result(title: &str, seqs: &[u64]) -> Value {
        serde_json::json!({ "title": title, "messageSeqs": seqs })
    }

    // The first eligible human message derives the deterministic fallback
    // once; later eligible messages never append a second title.
    #[test]
    fn first_eligible_message_appends_the_fallback_title() {
        let harness = harness();
        deliver_user_message(&harness, "s1", 1, "Build the login form");
        wait_append(&harness, "s1", "session/title");
        {
            let appends = harness.seams.appends.lock().expect("appends lock");
            assert_eq!(appends.len(), 1, "{appends:?}");
            assert_eq!(appends[0].0, "s1");
            assert_eq!(
                appends[0].2,
                serde_json::json!({
                    "title": "Build the login form",
                    "messageSeqs": [1],
                    "source": { "kind": "fallback" },
                })
            );
        }
        let snapshot = harness.service.get("s1").expect("read").expect("title");
        assert_eq!(snapshot.title, "Build the login form");
        assert_eq!(snapshot.message_seqs, vec![1]);
        assert_eq!(snapshot.source, TitleSource::Fallback);
        // The title event lands after the delivered user message (seq 1).
        assert_eq!(snapshot.event_seq, 2);
        assert_eq!(snapshot.updated_at, 42);
        deliver_user_message(&harness, "s1", 2, "Second message");
        marker_processed(&harness);
        harness.appends.try_recv().unwrap_err();
        harness.service.dispose();
    }

    // A rename supersedes in-flight work, pins the title with an empty
    // messageSeqs list, and stops every later automatic schedule.
    #[test]
    fn rename_pins_the_title_and_stops_scheduling() {
        let harness = harness();
        harness
            .service
            .register("prov", "first-prompt", endpoint())
            .expect("register");
        deliver_user_message(&harness, "s1", 1, "Before rename");
        wait_append(&harness, "s1", "session/title");
        let snapshot = harness
            .service
            .rename("s1", "  Pinned  Title  ")
            .expect("rename");
        wait_append(&harness, "s1", "session/title");
        assert_eq!(snapshot.title, "Pinned Title");
        assert_eq!(snapshot.message_seqs, Vec::<u64>::new());
        assert_eq!(snapshot.source, TitleSource::User);
        deliver_user_message(&harness, "s1", 2, "After rename");
        deliver_header(&harness, "s1", 3, "p", "m");
        marker_processed(&harness);
        harness.appends.try_recv().unwrap_err();
        assert!(
            harness
                .seams
                .requests
                .lock()
                .expect("requests lock")
                .is_empty()
        );
        harness.service.dispose();
    }

    // An input that normalizes to empty is the dsh SessionTitleInvalidError;
    // a non-live session and a disposed service carry their refusals.
    #[test]
    fn rename_refuses_an_empty_normalized_title() {
        let harness = harness();
        seed_session(&harness, "s1", Value::Null, Vec::new());
        assert_eq!(
            harness.service.rename("s1", ""),
            Err(TitleOpError::InvalidTitle)
        );
        assert_eq!(
            harness.service.rename("s1", " \u{1b}[31m \u{200b} "),
            Err(TitleOpError::InvalidTitle)
        );
        assert!(harness.service.get("s1").expect("read").is_none());
        assert_eq!(
            harness.service.rename("s9", "Anywhere"),
            Err(TitleOpError::Failed(
                "session \"s9\" is not live in this store".to_owned()
            ))
        );
        harness.service.dispose();
        assert_eq!(
            harness.service.rename("s1", "Late"),
            Err(TitleOpError::Failed(
                "session-title service disposed".to_owned()
            ))
        );
    }

    // Without a provider, refresh re-derives the fallback over a standing
    // user pin synchronously; with a provider, refresh supersedes and
    // starts one generation on the logged route.
    #[test]
    fn refresh_rederives_fallback_or_restarts_the_provider() {
        {
            let harness = harness();
            deliver_user_message(&harness, "s1", 1, "Fallback words here");
            wait_append(&harness, "s1", "session/title");
            harness.service.rename("s1", "Pinned").expect("rename");
            wait_append(&harness, "s1", "session/title");
            let snapshot = harness
                .service
                .refresh("s1")
                .expect("refresh")
                .expect("title");
            wait_append(&harness, "s1", "session/title");
            assert_eq!(snapshot.title, "Fallback words here");
            assert_eq!(snapshot.source, TitleSource::Fallback);
            assert_eq!(snapshot.message_seqs, vec![1]);
            {
                let appends = harness.seams.appends.lock().expect("appends lock");
                assert_eq!(appends.len(), 3, "{appends:?}");
                assert_eq!(
                    appends[2].2.get("source"),
                    Some(&serde_json::json!({ "kind": "fallback" }))
                );
            }
            harness.service.dispose();
        }

        {
            let harness = harness();
            harness
                .service
                .register("prov", "first-prompt", endpoint())
                .expect("register");
            seed_session(
                &harness,
                "s1",
                Value::Null,
                vec![seeded_user_message(7, "Seeded input")],
            );
            harness.seams.headers.lock().expect("headers lock").insert(
                "s1".to_owned(),
                serde_json::json!({ "provider": "p", "model": "m" }),
            );
            let (started_rx, release_tx) = gate(&harness);
            let handle = refresh_async(&harness);
            let request = started_rx.recv_timeout(WAIT).expect("generation starts");
            assert_eq!(request.get("sessionId"), Some(&serde_json::json!("s1")));
            assert_eq!(
                request.pointer("/route/provider"),
                Some(&serde_json::json!("p"))
            );
            assert_eq!(
                request.pointer("/route/model"),
                Some(&serde_json::json!("m"))
            );
            assert!(request.get("currentTitle").is_some(), "no title yet");
            let _ = release_tx.send(Ok(serde_json::json!({
                "title": "Provider Title",
                "messageSeqs": [7],
                "model": { "provider": "p", "model": "m" },
            })));
            let snapshot = handle
                .join()
                .expect("refresh thread")
                .expect("refresh")
                .expect("title");
            assert_eq!(snapshot.title, "Provider Title");
            assert_eq!(
                snapshot.source,
                TitleSource::Provider {
                    provider: "prov".to_owned(),
                    model: Some(ModelIdentity {
                        provider: "p".to_owned(),
                        model: "m".to_owned(),
                    }),
                }
            );
            wait_append(&harness, "s1", "session/title");
            {
                let appends = harness.seams.appends.lock().expect("appends lock");
                assert_eq!(appends.len(), 2, "{appends:?}");
                assert_eq!(
                    appends[1].2.get("source"),
                    Some(&serde_json::json!({
                        "kind": "provider",
                        "provider": "prov",
                        "model": { "provider": "p", "model": "m" },
                    }))
                );
            }
            harness.service.dispose();
        }
    }

    // A pending revision starts only on a request/header strictly later
    // than its message and carrying the registration; an early header
    // leaves the pending work in place.
    #[test]
    fn provider_starts_only_on_a_later_matching_header() {
        let harness = harness();
        harness
            .service
            .register("prov", "first-prompt", endpoint())
            .expect("register");
        let (started_rx, release_tx) = gate(&harness);
        deliver_user_message(&harness, "s1", 1, "First prompt");
        wait_append(&harness, "s1", "session/title");
        deliver_header(&harness, "s1", 1, "p", "m");
        marker_processed(&harness);
        started_rx.try_recv().unwrap_err();
        harness.appends.try_recv().unwrap_err();
        deliver_header(&harness, "s1", 2, "p", "m");
        let request = started_rx.recv_timeout(WAIT).expect("generation starts");
        assert_eq!(request.get("sessionId"), Some(&serde_json::json!("s1")));
        assert!(
            request.get("workId").and_then(Value::as_u64).is_some(),
            "the service issues a work id"
        );
        assert_eq!(
            request.pointer("/route/provider"),
            Some(&serde_json::json!("p"))
        );
        assert_eq!(
            request.pointer("/route/model"),
            Some(&serde_json::json!("m"))
        );
        let messages = request
            .get("messages")
            .and_then(Value::as_array)
            .expect("messages array");
        assert_eq!(messages.len(), 1);
        assert_eq!(messages[0].get("seq"), Some(&serde_json::json!(1)));
        assert!(request.get("currentTitle").is_some(), "fallback exists");
        let _ = release_tx.send(Ok(valid_result("Provider Title", &[1])));
        wait_append(&harness, "s1", "session/title");
        {
            let appends = harness.seams.appends.lock().expect("appends lock");
            assert_eq!(appends.len(), 3, "{appends:?}");
            assert_eq!(
                appends[2].2.get("source"),
                Some(&serde_json::json!({
                    "kind": "provider",
                    "provider": "prov",
                }))
            );
        }
        harness.service.dispose();
    }

    // A fork child keeps the fallback but never schedules a provider
    // generation, no matter how late the matching header arrives.
    #[test]
    fn forked_sessions_skip_provider_generation() {
        let harness = harness();
        harness
            .service
            .register("prov", "first-prompt", endpoint())
            .expect("register");
        let (started_rx, _release_tx) = gate(&harness);
        seed_session(
            &harness,
            "s1",
            serde_json::json!({ "parentSession": "parent-1" }),
            Vec::new(),
        );
        deliver_user_message(&harness, "s1", 1, "Fork child");
        wait_append(&harness, "s1", "session/title");
        deliver_header(&harness, "s1", 2, "p", "m");
        marker_processed(&harness);
        started_rx.try_recv().unwrap_err();
        harness.appends.try_recv().unwrap_err();
        harness.service.dispose();
    }

    // Supersession aborts the in-flight generation through the cancel
    // face, bumps the revision, and the stale completion's four-fold
    // check refuses the commit even for a valid result.
    #[test]
    fn supersession_cancels_and_refuses_stale_results() {
        let harness = harness();
        harness
            .service
            .register("prov", "first-prompt", endpoint())
            .expect("register");
        let (started_rx, release_tx) = gate(&harness);
        deliver_user_message(&harness, "s1", 1, "First prompt");
        wait_append(&harness, "s1", "session/title");
        deliver_header(&harness, "s1", 2, "p", "m");
        let request = started_rx.recv_timeout(WAIT).expect("generation starts");
        let work_id = request
            .get("workId")
            .and_then(Value::as_u64)
            .expect("work id");
        harness.service.rename("s1", "Mine").expect("rename");
        wait_append(&harness, "s1", "session/title");
        harness.cancels.recv_timeout(WAIT).expect("cancel fired");
        assert_eq!(
            *harness.seams.cancels.lock().expect("cancels lock"),
            vec![work_id]
        );
        // The stale completion arrives as a perfectly valid result; only
        // the currency check can refuse it. Disposing joins the generation
        // thread, so the observation after it is race-free.
        let _ = release_tx.send(Ok(valid_result("Stale", &[1])));
        harness.service.dispose();
        harness.appends.try_recv().unwrap_err();
        let snapshot = harness.service.get("s1").expect("read").expect("title");
        assert_eq!(snapshot.source, TitleSource::User);
    }

    // The provider slot is single: a second registration refuses with the
    // dsh diagnostic until the slot frees; the fr carrier folds the dsh
    // closing window (provider disposal in progress) to zero width, so the
    // only observable release is the disposed service, which refuses too.
    #[test]
    fn provider_registration_is_single_slot() {
        let harness = harness();
        harness
            .service
            .register("prov-a", "first-prompt", endpoint())
            .expect("register");
        assert_eq!(
            harness
                .service
                .register("prov-b", "first-prompt", endpoint()),
            Err("session-title provider \"prov-a\" is already registered".to_owned())
        );
        assert_eq!(
            harness
                .service
                .register("prov-a", "all-prompts", endpoint()),
            Err("session-title provider \"prov-a\" is already registered".to_owned())
        );
        assert_eq!(
            harness.service.register("", "first-prompt", endpoint()),
            Err("session-title provider id must be a non-empty string".to_owned())
        );
        assert_eq!(
            harness.service.register("prov", "sometimes", endpoint()),
            Err("session-title provider automatic mode is invalid".to_owned())
        );
        harness.service.dispose();
        assert_eq!(
            harness
                .service
                .register("prov-c", "first-prompt", endpoint()),
            Err("session-title service disposed".to_owned())
        );
    }

    // The malformed-result matrix (raw reply, expected dsh diagnostic).
    fn malformed_cases() -> Vec<(Value, &'static str)> {
        let seq_error =
            "session-title provider messageSeqs must be unique, ordered seqs from the request";
        vec![
            (
                serde_json::json!([1]),
                "session-title provider returned an invalid result",
            ),
            (
                serde_json::json!({ "messageSeqs": [3] }),
                "session-title provider title must be a string",
            ),
            (
                serde_json::json!({ "title": 5, "messageSeqs": [3] }),
                "session-title provider title must be a string",
            ),
            (
                serde_json::json!({ "title": "   ", "messageSeqs": [3] }),
                "session-title provider returned an empty title",
            ),
            (
                serde_json::json!({ "title": "T" }),
                "session-title provider must identify at least one source message seq",
            ),
            (
                serde_json::json!({ "title": "T", "messageSeqs": [] }),
                "session-title provider must identify at least one source message seq",
            ),
            (
                serde_json::json!({ "title": "T", "messageSeqs": [9] }),
                seq_error,
            ),
            (
                serde_json::json!({ "title": "T", "messageSeqs": [5, 3] }),
                seq_error,
            ),
            (
                serde_json::json!({ "title": "T", "messageSeqs": [3, 3] }),
                seq_error,
            ),
            (
                serde_json::json!({ "title": "T", "messageSeqs": [3, "x"] }),
                seq_error,
            ),
            (
                serde_json::json!({ "title": "T", "messageSeqs": [3], "model": {} }),
                "session-title provider result model must contain non-empty provider and model strings",
            ),
            (
                serde_json::json!({ "title": "T", "messageSeqs": [3], "model": { "provider": "", "model": "m" } }),
                "session-title provider result model must contain non-empty provider and model strings",
            ),
        ]
    }

    // Malformed provider results refuse with the dsh diagnostics verbatim
    // and keep the current title untouched; a valid result commits.
    #[test]
    fn malformed_provider_results_are_refused() {
        let harness = harness();
        harness
            .service
            .register("prov", "first-prompt", endpoint())
            .expect("register");
        seed_session(
            &harness,
            "s1",
            Value::Null,
            vec![
                seeded_user_message(3, "First"),
                seeded_user_message(5, "Second"),
            ],
        );
        harness.seams.headers.lock().expect("headers lock").insert(
            "s1".to_owned(),
            serde_json::json!({ "provider": "p", "model": "m" }),
        );
        let mut appends_after = 0;
        for (raw, message) in malformed_cases() {
            *harness.seams.script.lock().expect("script lock") = GenerateScript::Immediate(Ok(raw));
            let outcome = refresh_async(&harness).join().expect("refresh thread");
            assert_eq!(outcome, Err(TitleOpError::Failed(message.to_owned())));
            // The first call also derives the fallback (no title existed);
            // after that the title stays and no further append happens.
            appends_after =
                appends_after.max(harness.seams.appends.lock().expect("appends lock").len());
        }
        assert_eq!(appends_after, 1, "only the first fallback may append");
        *harness.seams.script.lock().expect("script lock") =
            GenerateScript::Immediate(Ok(serde_json::json!({
                "title": "Provider Title",
                "messageSeqs": [5],
                "model": { "provider": "p", "model": "m" },
            })));
        let snapshot = refresh_async(&harness)
            .join()
            .expect("refresh thread")
            .expect("refresh")
            .expect("title");
        assert_eq!(snapshot.title, "Provider Title");
        assert_eq!(
            snapshot.source,
            TitleSource::Provider {
                provider: "prov".to_owned(),
                model: Some(ModelIdentity {
                    provider: "p".to_owned(),
                    model: "m".to_owned(),
                }),
            }
        );
        assert_eq!(
            harness.seams.appends.lock().expect("appends lock").len(),
            2,
            "fallback plus the accepted provider title"
        );
        harness.service.dispose();
    }

    // The fold takes the latest session/title event with its durable
    // envelope facts; sessions without any title fold to nothing.
    #[test]
    fn fold_title_takes_the_latest_event() {
        let events = vec![
            seeded_user_message(1, "Input"),
            serde_json::json!({
                "type": "session/title",
                "seq": 2,
                "time": 10,
                "data": {
                    "title": "First",
                    "messageSeqs": [1],
                    "source": { "kind": "fallback" },
                },
            }),
            serde_json::json!({
                "type": "session/title",
                "seq": 3,
                "time": 20,
                "data": {
                    "title": "Pinned",
                    "messageSeqs": [],
                    "source": { "kind": "user" },
                },
            }),
            seeded_user_message(4, "Later input"),
        ];
        let snapshot = fold_session_title(&events).expect("latest title");
        assert_eq!(snapshot.title, "Pinned");
        assert_eq!(snapshot.message_seqs, Vec::<u64>::new());
        assert_eq!(snapshot.source, TitleSource::User);
        assert_eq!(snapshot.event_seq, 3);
        assert_eq!(snapshot.updated_at, 20);
        let untyped = vec![seeded_user_message(1, "Input")];
        assert!(fold_session_title(&untyped).is_none());
    }

    // The titleInput projection stays a bounded {first, count, lastSeq}
    // aggregate no matter how many eligible messages accumulate.
    #[test]
    fn fold_title_input_stays_bounded() {
        let mut events = Vec::new();
        for seq in 1_u64..=500 {
            events.push(seeded_user_message(seq * 2 - 1, &format!("message {seq}")));
            events.push(serde_json::json!({
                "type": "assistant/message",
                "seq": seq * 2,
                "time": 1,
                "data": {},
            }));
        }
        let state = fold_title_input(&events);
        assert_eq!(
            state.first,
            Some(UserMessage {
                seq: 1,
                text: "message 1".to_owned(),
            })
        );
        assert_eq!(state.count, 500);
        assert_eq!(state.last_seq, Some(999));
    }

    // The required limits validate as positive integers and the fallback
    // byte budget may not exceed the accepted-title budget.
    #[test]
    fn service_config_refuses_malformed_limits() {
        assert_eq!(
            resolve_service_config(&serde_json::json!(5)),
            Err("session-title: configuration is required".to_owned())
        );
        assert_eq!(
            resolve_service_config(&serde_json::json!({})),
            Err("session-title: fallback-max-words must be a positive integer".to_owned())
        );
        assert_eq!(
            resolve_service_config(&serde_json::json!({
                "fallback-max-words": 0,
                "fallback-max-bytes": 40,
                "max-title-bytes": 80,
            })),
            Err("session-title: fallbackMaxWords must be a positive integer".to_owned())
        );
        assert_eq!(
            resolve_service_config(&serde_json::json!({
                "fallback-max-words": 5,
                "fallback-max-bytes": 80,
                "max-title-bytes": 40,
            })),
            Err("session-title: fallbackMaxBytes must not exceed maxTitleBytes".to_owned())
        );
        assert_eq!(
            resolve_service_config(&serde_json::json!({
                "fallback-max-words": 5,
                "fallback-max-bytes": 40,
                "max-title-bytes": 80,
            })),
            Ok(ServiceConfig {
                fallback_max_words: 5,
                fallback_max_bytes: 40,
                max_title_bytes: 80,
            })
        );
    }

    /// The retention diagnostic surface: `Debug` reports the table sizes.
    ///
    /// The two tables that must shrink (`live`, `work`) and the generation
    /// list are exactly what an operator needs when a session looks stuck;
    /// printing only the config left the question unanswerable from a log.
    #[test]
    fn debug_reports_the_retention_table_sizes() {
        let harness = harness();
        let rendered = format!("{:?}", harness.service);
        assert!(
            rendered.contains("live: 2"),
            "Debug must report the live session count: {rendered}"
        );
        assert!(
            rendered.contains("work: 0"),
            "Debug must report the work table size: {rendered}"
        );
        assert!(
            rendered.contains("generations: 0"),
            "Debug must report the generation list size: {rendered}"
        );
        assert!(
            rendered.contains("disposed: false"),
            "Debug must report the disposal flag: {rendered}"
        );
    }
}
