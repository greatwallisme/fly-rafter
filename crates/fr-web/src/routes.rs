// Rust guideline compliant 2026-11-23
//! The route tables, the endpoint registry, and index-injection registration
//! (dsh `host/webserver/src/index.ts` route faces, ported over the wire).
//!
//! dsh registers in-process handler closures; a dylib boundary cannot carry a
//! closure, so every registration names a `{service, method}` endpoint the
//! listener `require`s on its worker thread (the fr-approval answerer
//! precedent). The tables themselves keep the dsh semantics verbatim:
//! `exact` matches the pathname and wins, `prefix` matches `p` and
//! `p/<anything>` with the longest prefix winning, one fallback seat, one
//! upgrade route per exact path.

use std::collections::BTreeMap;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// Route match kind: `Exact` matches the pathname verbatim; `Prefix` matches
/// `p` and `p/<anything>`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum RouteKind {
    /// Verbatim pathname match.
    Exact,
    /// The path and every path below it.
    Prefix,
}

impl RouteKind {
    /// The wire label (`exact` / `prefix`).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Exact => "exact",
            Self::Prefix => "prefix",
        }
    }
}

/// One registered endpoint: the providing service and its method selector.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Endpoint {
    /// The providing dougong service name.
    pub service: String,
    /// The method selector on that service.
    pub method: u32,
}

/// The request-body handling one `/api` exact route declares (appendix v3 §4.4;
/// the dsh `registerFetchRoute` `requestBody`).
///
/// The carrier reads the declaration BEFORE any body byte: `Buffered` routes
/// buffer under the connection row's dual cap, `Streaming` routes pump chunks to
/// the handler as they arrive.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum BodyMode {
    /// The body is read into memory under the buffered cap.
    #[default]
    Buffered,
    /// The body streams to the handler under backpressure.
    Streaming,
}

impl BodyMode {
    /// The wire label (`buffered` / `streaming`).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Buffered => "buffered",
            Self::Streaming => "streaming",
        }
    }
}

/// One named route registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Route {
    /// Match kind.
    pub kind: RouteKind,
    /// Absolute pathname, no trailing slash.
    pub path: String,
    /// The handler endpoint owning the full response lifecycle.
    pub handler: Endpoint,
    /// The request-body handling this route declares (defaults to `buffered`).
    pub body_mode: BodyMode,
    /// Optional per-route raw body byte ceiling (fr-own route registration
    /// field for handlers that enforce a configured body cap; `None` keeps
    /// the carrier default).
    pub max_body_bytes: Option<usize>,
}

impl Route {
    /// A `buffered` route (the absent-declaration default).
    #[must_use]
    pub const fn buffered(kind: RouteKind, path: String, handler: Endpoint) -> Self {
        Self {
            kind,
            path,
            handler,
            body_mode: BodyMode::Buffered,
            max_body_bytes: None,
        }
    }
}

/// One exact-path HTTP upgrade registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpgradeRoute {
    /// Absolute pathname, no trailing slash.
    pub path: String,
    /// The handler owning protocol negotiation and the upgraded socket.
    pub handler: Endpoint,
}

/// A refused registration (a misconfiguration, answered at the call site).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RegistrationError {
    message: String,
}

impl RegistrationError {
    /// The diagnostic text.
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }
}

impl std::fmt::Display for RegistrationError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for RegistrationError {}

/// One index-injection contributor: the endpoint whose reply carries its
/// current rows.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InjectionContributor {
    /// The rows-providing endpoint (fresh rows per render).
    pub rows: Endpoint,
}

/// One raw index tap: the endpoint transforming the rendered html.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct IndexTap {
    /// The html-to-html endpoint.
    pub transform: Endpoint,
}

/// The listener's registration tables.
///
/// Every mutator is the registration face; the worker threads read through
/// the immutable snapshots (an `Arc` of the table per dispatch, so a request
/// never holds the mutex while a handler call is in flight).
#[derive(Debug, Default)]
pub struct RouteTables {
    inner: Mutex<Tables>,
}

#[derive(Debug, Default)]
struct Tables {
    exact: BTreeMap<String, Route>,
    prefixes: BTreeMap<String, Route>,
    upgrades: BTreeMap<String, UpgradeRoute>,
    fallback: Option<Endpoint>,
    contributors: Vec<InjectionContributor>,
    taps: Vec<IndexTap>,
}

/// One immutable dispatch snapshot (cloned out per request).
#[derive(Debug, Clone, Default)]
pub struct RouteSnapshot {
    exact: BTreeMap<String, Route>,
    prefixes: BTreeMap<String, Route>,
    upgrades: BTreeMap<String, UpgradeRoute>,
    fallback: Option<Endpoint>,
    contributors: Vec<InjectionContributor>,
    taps: Vec<IndexTap>,
}

impl RouteSnapshot {
    /// The route the pathname dispatches to: an exact match first, then the
    /// longest matching prefix.
    #[must_use]
    pub fn match_route(&self, pathname: &str) -> Option<&Route> {
        if let Some(exact) = self.exact.get(pathname) {
            return Some(exact);
        }
        let mut best: Option<&Route> = None;
        for (prefix, route) in &self.prefixes {
            let matches = pathname == prefix || pathname.starts_with(&format!("{prefix}/"));
            if !matches {
                continue;
            }
            match best {
                Some(current) if current.path.len() >= prefix.len() => {}
                _ => best = Some(route),
            }
        }
        best
    }

    /// The fallback seat's endpoint (the static owner), when claimed.
    #[must_use]
    pub const fn fallback(&self) -> Option<&Endpoint> {
        self.fallback.as_ref()
    }

    /// The declared request-body mode for one pathname: the matched route's
    /// declaration, or `buffered` when nothing matches (the dsh default).
    #[must_use]
    pub fn body_mode(&self, pathname: &str) -> BodyMode {
        self.match_route(pathname)
            .map_or(BodyMode::Buffered, |route| route.body_mode)
    }

    /// The matched route's optional body byte ceiling.
    #[must_use]
    pub fn max_body_bytes(&self, pathname: &str) -> Option<usize> {
        self.match_route(pathname)
            .and_then(|route| route.max_body_bytes)
    }

    /// Every registered exact route path (the read-only snapshot face).
    #[must_use]
    pub fn exact_paths(&self) -> Vec<String> {
        self.exact.keys().cloned().collect()
    }

    /// Every registered prefix route path (the read-only snapshot face).
    #[must_use]
    pub fn prefix_paths(&self) -> Vec<String> {
        self.prefixes.keys().cloned().collect()
    }

    /// Every registered upgrade path (the read-only snapshot face).
    #[must_use]
    pub fn upgrade_paths(&self) -> Vec<String> {
        self.upgrades.keys().cloned().collect()
    }

    /// The upgrade route for one exact path.
    #[must_use]
    pub fn upgrade(&self, pathname: &str) -> Option<&UpgradeRoute> {
        self.upgrades.get(pathname)
    }

    /// The index-injection contributors in registration order.
    #[must_use]
    pub fn contributors(&self) -> &[InjectionContributor] {
        &self.contributors
    }

    /// The raw index taps in registration order.
    #[must_use]
    pub fn taps(&self) -> &[IndexTap] {
        &self.taps
    }
}

fn lock(tables: &Mutex<Tables>) -> std::sync::MutexGuard<'_, Tables> {
    tables
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner)
}

impl RouteTables {
    /// An empty table set.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            inner: Mutex::new(Tables {
                exact: BTreeMap::new(),
                prefixes: BTreeMap::new(),
                upgrades: BTreeMap::new(),
                fallback: None,
                contributors: Vec::new(),
                taps: Vec::new(),
            }),
        }
    }

    /// The dispatch snapshot.
    #[must_use]
    pub fn snapshot(&self) -> RouteSnapshot {
        let tables = lock(&self.inner);
        RouteSnapshot {
            exact: tables.exact.clone(),
            prefixes: tables.prefixes.clone(),
            upgrades: tables.upgrades.clone(),
            fallback: tables.fallback.clone(),
            contributors: tables.contributors.clone(),
            taps: tables.taps.clone(),
        }
    }

    /// Registers one named route; a duplicate `(kind, path)` refuses.
    ///
    /// # Errors
    ///
    /// A duplicate registration reports the kind and path.
    pub fn register(&self, route: Route) -> Result<(), RegistrationError> {
        let mut tables = lock(&self.inner);
        let table = match route.kind {
            RouteKind::Exact => &mut tables.exact,
            RouteKind::Prefix => &mut tables.prefixes,
        };
        if table.contains_key(&route.path) {
            let message = format!(
                "webserver: duplicate {} route \"{}\"",
                route.kind.label(),
                route.path
            );
            drop(tables);
            return Err(RegistrationError { message });
        }
        table.insert(route.path.clone(), route);
        drop(tables);
        Ok(())
    }

    /// Removes one named route (the disposer face).
    pub fn unregister(&self, kind: RouteKind, path: &str) {
        let mut tables = lock(&self.inner);
        let table = match kind {
            RouteKind::Exact => &mut tables.exact,
            RouteKind::Prefix => &mut tables.prefixes,
        };
        table.remove(path);
        drop(tables);
    }

    /// Registers an exact-path upgrade route; a duplicate path refuses.
    ///
    /// # Errors
    ///
    /// A duplicate path reports the path.
    pub fn register_upgrade(&self, route: UpgradeRoute) -> Result<(), RegistrationError> {
        let mut tables = lock(&self.inner);
        if tables.upgrades.contains_key(&route.path) {
            let message = format!("webserver: duplicate upgrade route \"{}\"", route.path);
            drop(tables);
            return Err(RegistrationError { message });
        }
        tables.upgrades.insert(route.path.clone(), route);
        drop(tables);
        Ok(())
    }

    /// Removes one upgrade route.
    pub fn unregister_upgrade(&self, path: &str) {
        let mut tables = lock(&self.inner);
        tables.upgrades.remove(path);
        drop(tables);
    }

    /// Claims the fallback seat; a second claim refuses, because two
    /// fallbacks cannot compose.
    ///
    /// # Errors
    ///
    /// A second claim reports the occupied seat.
    pub fn claim_fallback(&self, handler: Endpoint) -> Result<(), RegistrationError> {
        let mut tables = lock(&self.inner);
        if tables.fallback.is_some() {
            drop(tables);
            return Err(RegistrationError {
                message: "webserver: fallback already registered".to_owned(),
            });
        }
        tables.fallback = Some(handler);
        drop(tables);
        Ok(())
    }

    /// Releases the fallback seat.
    pub fn release_fallback(&self) {
        let mut tables = lock(&self.inner);
        tables.fallback = None;
        drop(tables);
    }

    /// Appends one index contributor (registration order is render order).
    pub fn add_contributor(&self, contributor: InjectionContributor) {
        let mut tables = lock(&self.inner);
        tables.contributors.push(contributor);
        drop(tables);
    }

    /// Removes one index contributor.
    pub fn remove_contributor(&self, contributor: &InjectionContributor) {
        let mut tables = lock(&self.inner);
        tables
            .contributors
            .retain(|existing| existing != contributor);
        drop(tables);
    }

    /// Appends one raw index tap (registration order is application order).
    pub fn add_tap(&self, tap: IndexTap) {
        let mut tables = lock(&self.inner);
        tables.taps.push(tap);
        drop(tables);
    }

    /// Removes one raw index tap.
    pub fn remove_tap(&self, tap: &IndexTap) {
        let mut tables = lock(&self.inner);
        tables.taps.retain(|existing| existing != tap);
        drop(tables);
    }
}

#[cfg(test)]
mod tests {
    use super::{
        Endpoint, IndexTap, InjectionContributor, Route, RouteKind, RouteTables, UpgradeRoute,
    };

    fn endpoint(method: u32) -> Endpoint {
        Endpoint {
            service: "test".to_owned(),
            method,
        }
    }

    fn route(kind: RouteKind, path: &str, method: u32) -> Route {
        Route::buffered(kind, path.to_owned(), endpoint(method))
    }

    #[test]
    fn an_exact_api_route_wins_over_the_rpc_prefix() {
        // The W2-a `/api` prefix seat must never shadow the W1-d exact routes:
        // `/api/file` is exact, `/api/session/list` falls to the prefix.
        let tables = RouteTables::new();
        tables
            .register(route(RouteKind::Exact, "/api/file", 11))
            .expect("exact file");
        tables
            .register(route(RouteKind::Prefix, "/api", 12))
            .expect("api prefix");
        let snapshot = tables.snapshot();
        assert_eq!(
            snapshot.match_route("/api/file").map(|r| r.handler.method),
            Some(11),
            "the exact route wins"
        );
        assert_eq!(
            snapshot
                .match_route("/api/session/list")
                .map(|r| r.handler.method),
            Some(12),
            "an unclaimed endpoint falls to the prefix"
        );
    }

    #[test]
    fn exact_beats_prefix_and_longest_prefix_wins() {
        let tables = RouteTables::new();
        tables
            .register(route(RouteKind::Exact, "/api/file", 1))
            .expect("exact");
        tables
            .register(route(RouteKind::Prefix, "/api", 2))
            .expect("prefix");
        tables
            .register(route(RouteKind::Prefix, "/api/deep", 3))
            .expect("deep prefix");
        let snapshot = tables.snapshot();
        assert_eq!(
            snapshot.match_route("/api/file").map(|r| r.handler.method),
            Some(1)
        );
        assert_eq!(
            snapshot.match_route("/api/other").map(|r| r.handler.method),
            Some(2)
        );
        assert_eq!(
            snapshot
                .match_route("/api/deep/leaf")
                .map(|r| r.handler.method),
            Some(3)
        );
        assert_eq!(
            snapshot.match_route("/api").map(|r| r.handler.method),
            Some(2)
        );
        assert_eq!(snapshot.match_route("/elsewhere"), None);
    }

    #[test]
    fn duplicate_route_and_second_fallback_are_errors() {
        let tables = RouteTables::new();
        tables
            .register(route(RouteKind::Exact, "/probe", 1))
            .expect("first");
        let duplicate = tables.register(route(RouteKind::Exact, "/probe", 2));
        assert_eq!(
            duplicate.expect_err("duplicate refuses").message(),
            "webserver: duplicate exact route \"/probe\""
        );
        tables.claim_fallback(endpoint(9)).expect("first fallback");
        let second = tables.claim_fallback(endpoint(10));
        assert_eq!(
            second.expect_err("second fallback refuses").message(),
            "webserver: fallback already registered"
        );
        tables.release_fallback();
        tables
            .claim_fallback(endpoint(11))
            .expect("registrable again");
        tables.unregister(RouteKind::Exact, "/probe");
        tables
            .register(route(RouteKind::Exact, "/probe", 3))
            .expect("registrable again");
    }

    #[test]
    fn upgrade_routes_are_exact_paths_with_one_owner() {
        let tables = RouteTables::new();
        tables
            .register_upgrade(UpgradeRoute {
                path: "/ws/known".to_owned(),
                handler: endpoint(1),
            })
            .expect("first upgrade");
        let duplicate = tables.register_upgrade(UpgradeRoute {
            path: "/ws/known".to_owned(),
            handler: endpoint(2),
        });
        assert!(duplicate.is_err(), "duplicate upgrade refuses");
        let snapshot = tables.snapshot();
        assert!(snapshot.upgrade("/ws/known").is_some());
        assert!(snapshot.upgrade("/ws/unknown").is_none());
    }

    #[test]
    fn contributors_and_taps_keep_registration_order() {
        let tables = RouteTables::new();
        tables.add_contributor(InjectionContributor { rows: endpoint(1) });
        tables.add_contributor(InjectionContributor { rows: endpoint(2) });
        tables.add_tap(IndexTap {
            transform: endpoint(7),
        });
        let snapshot = tables.snapshot();
        let methods: Vec<u32> = snapshot
            .contributors()
            .iter()
            .map(|c| c.rows.method)
            .collect();
        assert_eq!(methods, [1, 2]);
        assert_eq!(snapshot.taps()[0].transform.method, 7);
        tables.remove_contributor(&InjectionContributor { rows: endpoint(1) });
        let methods: Vec<u32> = tables
            .snapshot()
            .contributors()
            .iter()
            .map(|c| c.rows.method)
            .collect();
        assert_eq!(methods, [2]);
    }
}
