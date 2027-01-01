//! Credential-scoped `/models` cache with single-flight loads, background
//! refresh, and last-known-good retention (dsh `listing-cache.ts`).

use crate::listing::{ModelListing, request_model_listing};
use fr_llm::error::LlmError;
use sha2::{Digest, Sha256};
use std::fmt::Write as _;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::time::Duration;

/// Credential lookup callback for one listing scope.
type CredentialCallback = Arc<dyn Fn(&str) -> Option<Vec<(String, String)>> + Send + Sync>;
/// Listing load callback for one route.
type LoadCallback =
    Arc<dyn Fn(&str, &[(String, String)], u64) -> Result<ModelListing, LlmError> + Send + Sync>;

/// Listing endpoint and cache timing of one configuration generation (dsh
/// `ListingSettings`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListingSettings {
    /// Listing endpoint; it always shares the Messages origin.
    pub url: String,
    /// Deadline of one listing request and of a first-use wait.
    pub timeout_ms: u64,
    /// Listing age after which a refresh runs.
    pub max_age_ms: u64,
}

/// What request resolution reads (dsh `ListingView`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ListingView {
    /// Whether a credential is available for the listing endpoint.
    pub authenticated: bool,
    /// Last successful listing for this scope.
    pub listing: Option<ModelListing>,
}

/// Host-owned inputs of one cache instance (dsh `ListingCacheDependencies`).
#[derive(Clone)]
pub struct ListingDependencies {
    /// Latest route configuration; `None` stops following the listing.
    pub settings: Arc<dyn Fn() -> Option<ListingSettings> + Send + Sync>,
    /// Authorization headers for `url`; `None` means no credential.
    pub credential: CredentialCallback,
    /// Perform one listing request with headers and deadline.
    pub load: LoadCallback,
    /// Wall clock used for listing age.
    pub now_ms: Arc<dyn Fn() -> u64 + Send + Sync>,
    /// Report a loaded listing that differs from the retained one.
    pub info: Arc<dyn Fn(&str) + Send + Sync>,
    /// Report the first failure of a failing streak.
    pub warn: Arc<dyn Fn(&str) + Send + Sync>,
    /// Publish a changed view.
    pub changed: Arc<dyn Fn() + Send + Sync>,
}

impl std::fmt::Debug for ListingDependencies {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("ListingDependencies")
            .finish_non_exhaustive()
    }
}

#[derive(Debug, Default)]
struct State {
    scope: Option<String>,
    listing: Option<ModelListing>,
    settled_at: Option<u64>,
    inflight: bool,
    failing: bool,
    closed: bool,
    generation: u64,
    /// Load threads that have not yet decremented their slot; `dispose` waits
    /// for every slot so no callback can run after teardown returns.
    active_loads: usize,
}

/// One route's listing cache; each endpoint and credential pair has its own
/// scope.
#[derive(Debug)]
pub struct ModelListingCache {
    state: Arc<Mutex<State>>,
    condvar: Arc<Condvar>,
    closed: AtomicBool,
    dependencies: ListingDependencies,
    refresher: Mutex<Option<std::thread::JoinHandle<()>>>,
}

impl ModelListingCache {
    /// Creates the cache and its automatic-refresh thread (dsh
    /// `ModelListingCache` constructor).
    #[must_use]
    pub fn new(dependencies: ListingDependencies) -> Arc<Self> {
        let cache = Arc::new(Self {
            state: Arc::new(Mutex::new(State::default())),
            condvar: Arc::new(Condvar::new()),
            closed: AtomicBool::new(false),
            dependencies,
            refresher: Mutex::new(None),
        });
        let state = Arc::clone(&cache.state);
        let condvar = Arc::clone(&cache.condvar);
        let deps = cache.dependencies.clone();
        let handle = std::thread::Builder::new()
            .name("fr-llm-deepseek-listing".to_owned())
            .spawn(move || refresh_loop(state, condvar, deps))
            .ok();
        if let Some(handle) = handle
            && let Ok(mut slot) = cache.refresher.lock()
        {
            *slot = Some(handle);
        }
        cache
    }

    /// The last published view, without I/O (dsh `current`).
    #[must_use]
    pub fn current(&self) -> ListingView {
        let Ok(state) = self.state.lock() else {
            return ListingView {
                authenticated: false,
                listing: None,
            };
        };
        ListingView {
            authenticated: state.scope.is_some(),
            listing: state.listing.clone(),
        }
    }

    /// Resolve the view for the current credential: the first access of a
    /// scope waits for its load; later accesses return at once and refresh a
    /// stale listing in the background (dsh `view`).
    pub fn view(self: &Arc<Self>) -> ListingView {
        let Some(settings) = (self.dependencies.settings)() else {
            return self.current();
        };
        let credential = (self.dependencies.credential)(&settings.url);
        let scope = credential
            .as_ref()
            .map(|headers| format!("{}\n{}", settings.url, scope_hash(headers)));
        let Ok(mut state) = self.state.lock() else {
            return self.current();
        };
        if state.closed {
            return ListingView {
                authenticated: state.scope.is_some(),
                listing: state.listing.clone(),
            };
        }
        if scope != state.scope {
            state.scope = scope;
            state.listing = None;
            state.settled_at = None;
            state.failing = false;
            state.generation = state.generation.wrapping_add(1);
            state.inflight = false;
            self.condvar.notify_all();
        }
        let Some(headers) = credential else {
            return ListingView {
                authenticated: state.scope.is_some(),
                listing: state.listing.clone(),
            };
        };
        let now = (self.dependencies.now_ms)();
        let expired = state
            .settled_at
            .is_some_and(|settled| now.saturating_sub(settled) >= settings.max_age_ms);
        let first = state.settled_at.is_none();
        if first {
            if !state.inflight {
                start_load(
                    &self.state,
                    &self.condvar,
                    &self.dependencies,
                    &mut state,
                    &settings,
                    &headers,
                );
            }
            while state.inflight && !state.closed {
                state = match self.condvar.wait(state) {
                    Ok(waited) => waited,
                    Err(poisoned) => poisoned.into_inner(),
                };
            }
        } else if expired && !state.inflight {
            start_load(
                &self.state,
                &self.condvar,
                &self.dependencies,
                &mut state,
                &settings,
                &headers,
            );
        }
        ListingView {
            authenticated: state.scope.is_some(),
            listing: state.listing.clone(),
        }
    }

    /// Stops automatic refresh and waits for the active refresh thread (dsh
    /// `dispose`).
    pub fn dispose(&self) {
        self.closed.store(true, Ordering::SeqCst);
        if let Ok(mut state) = self.state.lock() {
            state.closed = true;
            state.generation = state.generation.wrapping_add(1);
        }
        self.condvar.notify_all();
        if let Ok(mut slot) = self.refresher.lock()
            && let Some(handle) = slot.take()
        {
            let _ = handle.join();
        }
        if let Ok(mut state) = self.state.lock() {
            while state.active_loads > 0 {
                state = match self.condvar.wait(state) {
                    Ok(waited) => waited,
                    Err(poisoned) => poisoned.into_inner(),
                };
            }
        }
    }
}

impl Drop for ModelListingCache {
    fn drop(&mut self) {
        self.dispose();
    }
}

fn scope_hash(headers: &[(String, String)]) -> String {
    let mut sorted: Vec<&(String, String)> = headers.iter().collect();
    sorted.sort_by(|left, right| left.0.cmp(&right.0));
    let mut hasher = Sha256::new();
    for (name, value) in sorted {
        hasher.update(name.as_bytes());
        hasher.update(b":");
        hasher.update(value.as_bytes());
        hasher.update(b"\n");
    }
    let digest = hasher.finalize();
    let mut hex = String::with_capacity(64);
    for byte in digest {
        let _ = write!(hex, "{byte:02x}");
    }
    hex
}

/// Releases one active-load slot on every exit path, including a panic in
/// the load or notification callbacks: `dispose` waits on `active_loads`, so
/// a leaked slot would hang teardown forever.
struct ActiveLoad {
    state: Arc<Mutex<State>>,
    condvar: Arc<Condvar>,
    generation: u64,
}

impl Drop for ActiveLoad {
    fn drop(&mut self) {
        let mut state = match self.state.lock() {
            Ok(guard) => guard,
            Err(poisoned) => poisoned.into_inner(),
        };
        if state.generation == self.generation {
            state.inflight = false;
        }
        state.active_loads = state.active_loads.saturating_sub(1);
        drop(state);
        self.condvar.notify_all();
    }
}

/// Starts one single-flight load for `settings` (the caller holds the state
/// lock and guarantees `!state.inflight`).
fn start_load(
    state_lock: &Arc<Mutex<State>>,
    condvar: &Arc<Condvar>,
    deps: &ListingDependencies,
    state: &mut State,
    settings: &ListingSettings,
    headers: &[(String, String)],
) {
    state.inflight = true;
    state.generation = state.generation.wrapping_add(1);
    state.active_loads += 1;
    let generation = state.generation;
    let settings = settings.clone();
    let headers = headers.to_vec();
    let state_lock = Arc::clone(state_lock);
    let condvar = Arc::clone(condvar);
    let load = Arc::clone(&deps.load);
    let now_ms = Arc::clone(&deps.now_ms);
    let info = Arc::clone(&deps.info);
    let warn = Arc::clone(&deps.warn);
    let changed = Arc::clone(&deps.changed);
    let spawned = std::thread::Builder::new()
        .name("fr-llm-deepseek-listing-load".to_owned())
        .spawn(move || {
            let active = ActiveLoad {
                state: Arc::clone(&state_lock),
                condvar: Arc::clone(&condvar),
                generation,
            };
            let result = load(&settings.url, &headers, settings.timeout_ms);
            let mut state = match state_lock.lock() {
                Ok(guard) => guard,
                Err(poisoned) => poisoned.into_inner(),
            };
            if generation != state.generation {
                // A rescope or dispose released the in-flight flag; the
                // guard releases our active-load slot so dispose can finish.
                drop(state);
                drop(active);
                return;
            }
            let now = now_ms();
            match result {
                Ok(listing) => {
                    let changed_listing = state.listing.as_ref() != Some(&listing);
                    state.listing = Some(listing);
                    state.settled_at = Some(now);
                    state.failing = false;
                    drop(state);
                    if changed_listing {
                        info(&format!("model listing from {} loaded", settings.url));
                        changed();
                    }
                    let mut state = match state_lock.lock() {
                        Ok(guard) => guard,
                        Err(poisoned) => poisoned.into_inner(),
                    };
                    if generation == state.generation {
                        state.inflight = false;
                    }
                    drop(state);
                    drop(active);
                }
                Err(error) => {
                    if !state.failing {
                        let fallback = if state.listing.is_none() {
                            "using the bundled catalog"
                        } else {
                            "keeping the previous catalog"
                        };
                        warn(&format!(
                            "model listing from {} failed ({}); {fallback}",
                            settings.url, error
                        ));
                    }
                    state.settled_at = Some(now);
                    state.failing = true;
                    state.inflight = false;
                    drop(state);
                    drop(active);
                }
            }
        });
    if spawned.is_err() {
        state.inflight = false;
        state.active_loads = state.active_loads.saturating_sub(1);
        state.settled_at = Some((deps.now_ms)());
    }
}

/// The automatic-refresh loop: waits until the retained listing reaches its
/// max age, then loads it again while the route still follows a listing.
#[expect(
    clippy::needless_pass_by_value,
    reason = "thread entry owns its Arc handles for the cache lifetime"
)]
fn refresh_loop(state_lock: Arc<Mutex<State>>, condvar: Arc<Condvar>, deps: ListingDependencies) {
    loop {
        let Some(settings) = (deps.settings)() else {
            let Ok(state) = state_lock.lock() else {
                return;
            };
            if state.closed {
                return;
            }
            let _ = condvar.wait_timeout(state, Duration::from_millis(1_000));
            continue;
        };
        if settings.max_age_ms == 0 {
            let Ok(state) = state_lock.lock() else {
                return;
            };
            if state.closed {
                return;
            }
            let _ = condvar.wait_timeout(state, Duration::from_millis(1_000));
            continue;
        }
        let credential = (deps.credential)(&settings.url);
        let now = (deps.now_ms)();
        let Ok(mut state) = state_lock.lock() else {
            return;
        };
        if state.closed {
            return;
        }
        let Some(settled) = state.settled_at else {
            let _ = condvar.wait_timeout(state, Duration::from_millis(1_000));
            continue;
        };
        let due = settled.saturating_add(settings.max_age_ms);
        if now >= due
            && !state.inflight
            && let Some(headers) = credential
        {
            start_load(
                &state_lock,
                &condvar,
                &deps,
                &mut state,
                &settings,
                &headers,
            );
        }
        let wait = Duration::from_millis(due.saturating_sub((deps.now_ms)()).max(1));
        let _ = condvar.wait_timeout(state, wait);
    }
}

/// The default load callback over the production `Fetch` (dsh
/// `requestModelListing` default).
#[must_use]
pub fn fetch_loader(fetch: Arc<dyn fr_net::http::Fetch>) -> LoadCallback {
    Arc::new(move |url, headers, timeout_ms| {
        request_model_listing(url, headers, timeout_ms, Arc::clone(&fetch))
    })
}
