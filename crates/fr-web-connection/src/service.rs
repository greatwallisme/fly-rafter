// Rust guideline compliant 2026-11-23
//! The connection service: one decision face over the fence, the auth cookie,
//! and the Peer table (appendix v3 §4; dsh `rpc-host.ts` `admit` /
//! `authorizeIndex` / `authorizeConnect` ported to pure decisions).
//!
//! The carrier holds the socket; this module answers what the carrier writes:
//! admit (403 vs 401 vs the live Peer), the index authorization (a `303` mint,
//! a `401`, or "serve"), and the `/connect` exchange (a `302` with the API
//! cookie, a `400` for a bad declaration, a `401`/`403`). Every decision is
//! total and returns bytes-shaped outcomes so the shell needs no harness
//! concepts and the tests assert the user-visible shape.

use crate::auth::{AuthError, BrowserAuth, COOKIE_VERSION_API, decode_secret, request_audience};
use crate::authority::{RequestFacts, Scheme, TrustFence};
use crate::peer::{Admission, Interactions, PeerTable};

/// One response the carrier writes verbatim (status, header rows, body).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Decision {
    /// The HTTP status.
    pub status: u16,
    /// The response header rows in wire order.
    pub headers: Vec<(String, String)>,
    /// The response body bytes (empty when absent).
    pub body: Vec<u8>,
}

impl Decision {
    /// A bodiless decision.
    #[must_use]
    const fn bare(status: u16) -> Self {
        Self {
            status,
            headers: Vec::new(),
            body: Vec::new(),
        }
    }

    /// A plain-text decision (`content-type: text/plain; charset=utf-8`).
    #[must_use]
    fn text(status: u16, body: &str) -> Self {
        Self {
            status,
            headers: vec![(
                "content-type".to_owned(),
                "text/plain; charset=utf-8".to_owned(),
            )],
            body: body.as_bytes().to_vec(),
        }
    }

    /// One header's first value by case-insensitive name.
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// The index authorization outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IndexOutcome {
    /// The carrier serves the index bytes.
    Serve,
    /// The carrier writes this response instead of the index.
    Respond(Decision),
}

/// The provider of the durable signing secret (credentials `modifyRecord`).
///
/// The shell reaches the `credentials` service over the vtable; tests script
/// a fake. The activation calls [`SecretStore::load_or_create`] once; a
/// malformed record refuses the activation (fail-closed, no temporary-key
/// fallback).
pub trait SecretStore {
    /// Loads the `web-connection/browser-session` secret, creating a fresh one
    /// when the record is absent.
    ///
    /// # Errors
    ///
    /// Surfaces the record-format refusal or the transport failure.
    fn load_or_create(&self) -> Result<[u8; crate::auth::SECRET_BYTES], String>;
}

/// The connection service's fixed facts and live state.
#[derive(Debug)]
pub struct Connection {
    fence: TrustFence,
    auth: BrowserAuth,
    peers: PeerTable,
    max_request_body_bytes: usize,
}

impl Connection {
    /// Builds the service: validates the fence (fail-loud), mints the launch
    /// token, wraps the signing key, and creates the Peer table.
    ///
    /// # Errors
    ///
    /// Returns the fence refusal, the entropy failure, or the cookie-lifetime
    /// overflow — every one fails the activation.
    pub fn new(
        trusted_hosts: &[String],
        bind_host: Option<&str>,
        scheme: Scheme,
        secret: [u8; crate::auth::SECRET_BYTES],
        cookie_max_age_days: u32,
        max_request_body_bytes: usize,
    ) -> Result<Self, String> {
        let fence = TrustFence::new(trusted_hosts, bind_host, scheme)
            .map_err(|error| error.message().to_owned())?;
        let launch_token =
            crate::auth::random_token().map_err(|error| error.message().to_owned())?;
        let auth = BrowserAuth::new(
            launch_token,
            crate::auth::SigningKey::new(secret),
            cookie_max_age_days,
        )
        .map_err(|error| error.message().to_owned())?;
        let peers = PeerTable::new()?;
        Ok(Self {
            fence,
            auth,
            peers,
            max_request_body_bytes,
        })
    }

    /// The authenticated launch URL for an application root.
    ///
    /// # Errors
    ///
    /// Surfaces the duplicate-token refusal.
    pub fn authenticated_url(&self, base_url: &str) -> Result<String, AuthError> {
        self.auth.authenticated_url(base_url)
    }

    /// The `/api` buffered body cap (the carrier reads it once).
    #[must_use]
    pub const fn max_request_body_bytes(&self) -> usize {
        self.max_request_body_bytes
    }

    /// The listener scheme (the carrier's cookie `Secure` flag follows it).
    #[must_use]
    pub const fn scheme(&self) -> Scheme {
        self.fence.scheme()
    }

    /// Admits one `/api` or `/connect` request: `403` for an untrusted
    /// authority, `401` for a trusted-but-unauthenticated request, the live
    /// Peer otherwise.
    #[must_use]
    pub fn admit(&self, facts: &RequestFacts, now_millis: u64) -> AdmissionDecision {
        if !self.fence.is_trusted(facts) {
            return AdmissionDecision::Forbidden;
        }
        let scheme = self.scheme();
        if self.auth.is_authenticated(facts, scheme, now_millis) {
            let peer = self.peers.browser_peer();
            return AdmissionDecision::Peer(peer);
        }
        if let Some(id) = self.auth.authenticate_api(facts, scheme, now_millis)
            && let Some(peer) = self.peers.api_peer(&id)
        {
            return AdmissionDecision::Peer(peer);
        }
        AdmissionDecision::Unauthenticated
    }

    /// Authorizes one index request, owning the `303`/`401` response.
    ///
    /// The token is consumed only at `GET /`; anywhere else (and any
    /// `Authorization` header) is not a token channel.
    #[must_use]
    pub fn authorize_index(
        &self,
        facts: &RequestFacts,
        method: &str,
        pathname: &str,
        token: Option<&str>,
        now_millis: u64,
    ) -> IndexOutcome {
        let scheme = self.scheme();
        if let Some(token) = token {
            if method.eq_ignore_ascii_case("GET") && pathname == "/" {
                if self.auth.token_matches(token) {
                    return IndexOutcome::Respond(
                        self.mint_browser_cookie(facts, scheme, now_millis),
                    );
                }
                if self.auth.is_authenticated(facts, scheme, now_millis) {
                    // A stale token query with a live cookie: redirect to the
                    // clean URL without minting a second cookie.
                    return IndexOutcome::Respond(redirect_no_cookie(303, "./"));
                }
            }
            return IndexOutcome::Respond(Self::write_unauthorized(method));
        }
        if self.auth.is_authenticated(facts, scheme, now_millis) {
            return IndexOutcome::Serve;
        }
        IndexOutcome::Respond(Self::write_unauthorized(method))
    }

    /// Exchanges the launch token on `/connect` for an API Peer and its v2
    /// cookie.
    ///
    /// # Errors
    ///
    /// A malformed `interactions` declaration answers `400` (the carrier maps
    /// the returned [`Decision`]).
    #[must_use]
    pub fn authorize_connect(
        &self,
        facts: &RequestFacts,
        method: &str,
        pathname: &str,
        query: &str,
        now_millis: u64,
    ) -> Decision {
        let declarations = query_values(query, "interactions");
        let interactions = match declarations.as_slice() {
            [] => Interactions::None,
            [single] => match Interactions::parse(single) {
                Some(interactions) => interactions,
                None => {
                    return Decision::text(
                        400,
                        "interactions must be declared once as answer or none\n",
                    );
                }
            },
            _ => {
                return Decision::text(
                    400,
                    "interactions must be declared once as answer or none\n",
                );
            }
        };
        if !self.fence.is_trusted(facts) {
            return Decision::bare(403);
        }
        let scheme = self.scheme();
        let tokens = query_values(query, crate::auth::TOKEN_QUERY);
        let Ok(audience) = request_audience(facts, scheme) else {
            return Self::write_unauthorized(method);
        };
        let authorized = method.eq_ignore_ascii_case("GET")
            && pathname == crate::auth::CONNECT_PATH
            && tokens.len() == 1
            && self.auth.token_matches(&tokens[0]);
        if !authorized {
            return Self::write_unauthorized(method);
        }
        let peer_id = match self.peers.publish_api_peer(interactions) {
            Ok(id) => id,
            Err(error) => {
                return Decision::text(500, &format!("{error}\n"));
            }
        };
        let max_age = self.auth.max_age_millis();
        let expires_at = now_millis.saturating_add(max_age);
        let cookie = self.auth.api_cookie(
            &audience,
            &peer_id,
            now_millis,
            expires_at,
            scheme == Scheme::Https,
        );
        let mut response = redirect_no_cookie(302, crate::auth::MUX_PATH);
        response.headers.push(("set-cookie".to_owned(), cookie));
        response
    }

    /// Admits one `/api` mux upgrade: the Peer plus a release, or `409`/`401`.
    #[must_use]
    pub fn admit_socket(&self, facts: &RequestFacts, now_millis: u64) -> SocketAdmission {
        if !self.fence.is_trusted(facts) {
            return SocketAdmission::Rejected(403);
        }
        let scheme = self.scheme();
        // A browser cookie shares the browser Peer (never socket-owned).
        if self.auth.is_authenticated(facts, scheme, now_millis) {
            let peer = self.peers.browser_peer();
            return SocketAdmission::Browser(peer);
        }
        let Some(id) = self.auth.authenticate_api(facts, scheme, now_millis) else {
            return SocketAdmission::Rejected(401);
        };
        match self.peers.admit_api_socket(&id) {
            Admission::Admitted(admission) => SocketAdmission::Admitted {
                peer: admission.peer,
                release_id: id,
            },
            Admission::Duplicate => SocketAdmission::Rejected(409),
            Admission::Unauthenticated => SocketAdmission::Rejected(401),
        }
    }

    /// Releases one API mux socket (idempotent).
    pub fn release_socket(&self, peer_id: &str) {
        self.peers.release_api_peer(peer_id);
    }

    /// Mints the browser cookie and the `303` to the clean `./`.
    fn mint_browser_cookie(
        &self,
        facts: &RequestFacts,
        scheme: Scheme,
        now_millis: u64,
    ) -> Decision {
        let Ok(audience) = request_audience(facts, scheme) else {
            return Decision::bare(401);
        };
        let max_age = self.auth.max_age_millis();
        let expires_at = now_millis.saturating_add(max_age);
        let cookie =
            self.auth
                .browser_cookie(&audience, now_millis, expires_at, scheme == Scheme::Https);
        let mut response = redirect_no_cookie(303, "./");
        response.headers.push(("set-cookie".to_owned(), cookie));
        response
    }

    /// The shared `401` (a `HEAD` carries no body, the reference's rule).
    fn write_unauthorized(method: &str) -> Decision {
        let mut response = Decision::text(
            401,
            "fr web authentication required; reopen the URL printed by fr web.\n",
        );
        if method.eq_ignore_ascii_case("HEAD") {
            response.body.clear();
        }
        response
    }
}

/// The admit verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum AdmissionDecision {
    /// The request speaks for this Peer.
    Peer(crate::peer::Peer),
    /// The authority is untrusted (`403`).
    Forbidden,
    /// The authority is trusted but no live credential (`401`).
    Unauthenticated,
}

/// The mux socket verdict.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum SocketAdmission {
    /// The shared browser Peer (never owns the socket).
    Browser(crate::peer::Peer),
    /// An API Peer that now owns the socket; release by `release_id`.
    Admitted {
        /// The admitted Peer.
        peer: crate::peer::Peer,
        /// The id the carrier passes to [`Connection::release_socket`].
        release_id: String,
    },
    /// The refusal status (`401` or `409`).
    Rejected(u16),
}

/// A `3xx` redirect with `cache-control: no-store` and `no-referrer`.
fn redirect_no_cookie(status: u16, location: &str) -> Decision {
    Decision {
        status,
        headers: vec![
            ("cache-control".to_owned(), "no-store".to_owned()),
            ("location".to_owned(), location.to_owned()),
            ("referrer-policy".to_owned(), "no-referrer".to_owned()),
        ],
        body: Vec::new(),
    }
}

/// Every value of one query parameter (`a=1&a=2` → `["1", "2"]`).
fn query_values(query: &str, name: &str) -> Vec<String> {
    query
        .split('&')
        .filter(|pair| !pair.is_empty())
        .filter_map(|pair| pair.split_once('='))
        .filter(|(key, _)| *key == name)
        .map(|(_, value)| value.to_owned())
        .collect()
}

/// Loads one activation's signing secret through a [`SecretStore`].
///
/// # Errors
///
/// Surfaces the store's record refusal (a non-grant kind or a secret that is
/// not 32 bytes), never a fallback key.
pub fn load_signing_secret(
    store: &dyn SecretStore,
) -> Result<[u8; crate::auth::SECRET_BYTES], String> {
    store.load_or_create()
}

/// Decodes a stored secret payload (`{version, secret}`) into the 32 bytes.
///
/// # Errors
///
/// Returns the record-format refusal the activation reports.
pub fn decode_stored_secret(
    payload: &serde_json::Value,
) -> Result<[u8; crate::auth::SECRET_BYTES], String> {
    let version = payload
        .get("version")
        .and_then(serde_json::Value::as_u64)
        .ok_or_else(|| "browser-session credential record carries no version".to_owned())?;
    if version != crate::auth::STORED_SECRET_VERSION {
        return Err(format!(
            "client-connection: browser-session credential record version {version} is unsupported"
        ));
    }
    let secret = payload
        .get("secret")
        .and_then(serde_json::Value::as_str)
        .ok_or_else(|| {
            "client-connection: browser-session credential record has no secret".to_owned()
        })?;
    decode_secret(secret).map_err(|error| {
        format!(
            "client-connection: browser-session credential record is invalid: {}",
            error.message()
        )
    })
}

/// The stored-record version the API cookie payload uses (`2`).
pub const API_COOKIE_VERSION: u64 = COOKIE_VERSION_API;

#[cfg(test)]
mod tests {
    use super::{
        API_COOKIE_VERSION, AdmissionDecision, Connection, IndexOutcome, SecretStore,
        SocketAdmission, decode_stored_secret, query_values,
    };
    use crate::authority::{RequestFacts, Scheme};

    struct FakeStore {
        result: Result<[u8; 32], String>,
    }

    impl SecretStore for FakeStore {
        fn load_or_create(&self) -> Result<[u8; 32], String> {
            self.result.clone()
        }
    }

    fn facts(pairs: &[(&str, &str)]) -> RequestFacts {
        RequestFacts::new(
            pairs
                .iter()
                .map(|(key, value)| ((*key).to_owned(), (*value).to_owned()))
                .collect(),
        )
    }

    fn connection(trusted: &[&str], bind: Option<&str>, scheme: Scheme) -> Connection {
        let owned: Vec<String> = trusted.iter().map(|entry| (*entry).to_owned()).collect();
        Connection::new(&owned, bind, scheme, [9_u8; 32], 30, 8).expect("connection")
    }

    const NOW: u64 = 1_000_000_000_000;

    #[test]
    fn trust_failure_is_403_and_unauthenticated_is_401() {
        let conn = connection(&[], Some("127.0.0.1"), Scheme::Http);
        assert_eq!(
            conn.admit(&facts(&[("host", "evil.example:3080")]), NOW),
            AdmissionDecision::Forbidden
        );
        assert_eq!(
            conn.admit(&facts(&[("host", "127.0.0.1:3080")]), NOW),
            AdmissionDecision::Unauthenticated
        );
    }

    #[test]
    fn index_token_mints_the_303_with_a_cookie() {
        let conn = connection(&[], Some("127.0.0.1"), Scheme::Http);
        let request = facts(&[("host", "127.0.0.1:3080")]);
        let IndexOutcome::Respond(response) =
            conn.authorize_index(&request, "GET", "/", Some(conn.auth.launch_token()), NOW)
        else {
            panic!("a valid token mints the redirect");
        };
        assert_eq!(response.status, 303);
        assert_eq!(response.header("location"), Some("./"));
        assert!(
            response
                .header("set-cookie")
                .is_some_and(|cookie| cookie.starts_with("fr-auth-")),
            "the redirect sets the signed cookie"
        );
        // A missing/bad token is the 401 channel; the index bytes never serve.
        let IndexOutcome::Respond(refused) =
            conn.authorize_index(&request, "GET", "/", Some("wrong"), NOW)
        else {
            panic!("a bad token refuses");
        };
        assert_eq!(refused.status, 401);
        assert_eq!(
            conn.authorize_index(&request, "GET", "/", None, NOW),
            IndexOutcome::Respond(refused),
            "no cookie and no token refuses"
        );
    }

    #[test]
    fn connect_rejects_invalid_or_repeated_interactions() {
        let conn = connection(&[], Some("127.0.0.1"), Scheme::Http);
        let request = facts(&[("host", "127.0.0.1:3080")]);
        for query in [
            "interactions=bogus",
            "interactions=answer&interactions=none",
        ] {
            let response = conn.authorize_connect(&request, "GET", "/connect", query, NOW);
            assert_eq!(response.status, 400, "{query}");
            assert!(
                String::from_utf8_lossy(&response.body).contains("answer or none"),
                "{query}"
            );
        }
    }

    #[test]
    fn connect_mints_the_302_with_an_api_cookie() {
        let conn = connection(&[], Some("127.0.0.1"), Scheme::Http);
        let request = facts(&[("host", "127.0.0.1:3080")]);
        let query = format!("token={}&interactions=none", conn.auth.launch_token());
        let response = conn.authorize_connect(&request, "GET", "/connect", &query, NOW);
        assert_eq!(response.status, 302);
        assert_eq!(response.header("location"), Some("./api/remote.mux"));
        assert_eq!(API_COOKIE_VERSION, 2);
        assert!(
            response
                .header("set-cookie")
                .is_some_and(|cookie| cookie.contains(".v2.") || cookie.contains("=v2.")),
            "the API cookie carries payload version 2"
        );
        // An invalid token refuses through the 401 channel.
        let refused = conn.authorize_connect(&request, "GET", "/connect", "token=nope", NOW);
        assert_eq!(refused.status, 401);
    }

    #[test]
    fn browser_peer_is_shared_and_never_socket_owned() {
        let conn = connection(&[], Some("127.0.0.1"), Scheme::Http);
        let request = facts(&[("host", "127.0.0.1:3080")]);
        // Mint a browser cookie by hand through the auth helper.
        let audience = crate::auth::request_audience(&request, Scheme::Http).expect("audience");
        let cookie = conn.auth.browser_cookie(&audience, NOW, NOW + 1000, false);
        let authed = facts(&[("host", "127.0.0.1:3080"), ("cookie", &cookie)]);
        let first = conn.admit_socket(&authed, NOW);
        let second = conn.admit_socket(&authed, NOW);
        assert!(matches!(first, SocketAdmission::Browser(_)));
        assert!(matches!(second, SocketAdmission::Browser(_)));
        if let (SocketAdmission::Browser(a), SocketAdmission::Browser(b)) = (first, second) {
            assert_eq!(a.id, b.id, "both requests share the browser peer");
            assert!(!a.owns_socket, "the browser peer never owns a socket");
        }
    }

    #[test]
    fn secret_loads_from_credentials_and_rejects_bad_format() {
        // A secret store that refuses fails the activation (load_signing_secret),
        // so no temporary key can exist; a bad record kind refuses the decode.
        let store = FakeStore {
            result: Err("record kind is not grant".to_owned()),
        };
        super::load_signing_secret(&store).expect_err("a refused store fails activation");
        let good = FakeStore {
            result: Ok([1_u8; 32]),
        };
        assert_eq!(super::load_signing_secret(&good).expect("ok"), [1_u8; 32]);
        let bad_version = serde_json::json!({"version": 99, "secret": "AAAA"});
        decode_stored_secret(&bad_version).expect_err("bad version refuses");
        let short = serde_json::json!({"version": 1, "secret": "AAAA"});
        decode_stored_secret(&short).expect_err("short secret refuses");
    }

    #[test]
    fn query_values_collects_every_declaration() {
        assert_eq!(
            query_values("a=1&b=2&a=3", "a"),
            vec!["1".to_owned(), "3".to_owned()]
        );
        assert_eq!(query_values("a=1", "b"), Vec::<String>::new());
    }
}
