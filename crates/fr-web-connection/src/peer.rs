// Rust guideline compliant 2026-11-23
//! The Peer table: one admission party, its principal, its interactions, and
//! its lifetime (appendix v3 §4.3; dsh `client/connection/src/peer.ts` +
//! `rpc-host.ts` peer bookkeeping ported).
//!
//! One shared browser Peer serves every authenticated browser request; API
//! Peers are minted per `/connect`. A Peer speaks for one principal
//! (`owner`) and declares whether it answers human interactions (`answer`) or
//! not (`none`). The `ownsSocket` flag is the one-socket cleanup right: a
//! second `/api` mux upgrade with the same API cookie refuses with `409`, and
//! releasing the owner disposes the Peer so later requests with that cookie
//! answer `401`.

use std::collections::BTreeMap;
use std::sync::Mutex;

use crate::auth::random_token;

/// Whether a Peer participates in forwarded human interactions (dsh
/// `ConnectionInteractions`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interactions {
    /// The Peer answers waterfall interactions (the browser default).
    Answer,
    /// The Peer never answers (non-page API callers).
    None,
}

impl Interactions {
    /// The wire label (`answer` / `none`).
    #[must_use]
    pub const fn label(self) -> &'static str {
        match self {
            Self::Answer => "answer",
            Self::None => "none",
        }
    }

    /// Parses one declaration; only the two tokens are accepted.
    #[must_use]
    pub fn parse(text: &str) -> Option<Self> {
        match text {
            "answer" => Some(Self::Answer),
            "none" => Some(Self::None),
            _ => None,
        }
    }
}

/// One admitted Peer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Peer {
    /// The unique UUID minted at admission.
    pub id: String,
    /// The principal kind this Peer speaks for (`owner`).
    pub principal: String,
    /// Whether it answers interactions.
    pub interactions: Interactions,
    /// Whether it holds the one-socket cleanup right.
    pub owns_socket: bool,
    /// Whether it is disposed (every later request with its cookie refuses).
    pub disposed: bool,
}

impl Peer {
    /// A fresh owner Peer with the given interactions and id.
    #[must_use]
    pub fn owner(id: String, interactions: Interactions) -> Self {
        Self {
            id,
            principal: "owner".to_owned(),
            interactions,
            owns_socket: false,
            disposed: false,
        }
    }
}

/// The outcome of admitting one socket.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Admission {
    /// The Peer and its idempotent release.
    Admitted(PeerAdmission),
    /// A duplicate API socket (`409`).
    Duplicate,
    /// The Peer is gone (`401`; a released API cookie).
    Unauthenticated,
}

/// One admitted socket's Peer handle and release.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerAdmission {
    /// The admitted Peer (after the owns-socket flag is set).
    pub peer: Peer,
    /// Whether a release is meaningful (an API socket; the browser never owns
    /// a socket).
    pub socket_owned: bool,
}

/// The Peer table (the shared browser Peer plus the API Peers).
#[derive(Debug)]
pub struct PeerTable {
    inner: Mutex<Inner>,
}

#[derive(Debug)]
struct Inner {
    browser: Peer,
    api: BTreeMap<String, Peer>,
}

impl PeerTable {
    /// Builds a table with one shared browser Peer (owner, answering).
    ///
    /// # Errors
    ///
    /// Surfaces the entropy failure minting the browser Peer id.
    pub fn new() -> Result<Self, String> {
        let browser = Peer::owner(
            random_token().map_err(|error| error.message().to_owned())?,
            Interactions::Answer,
        );
        Ok(Self {
            inner: Mutex::new(Inner {
                browser,
                api: BTreeMap::new(),
            }),
        })
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// The shared browser Peer (never socket-owned).
    #[must_use]
    pub fn browser_peer(&self) -> Peer {
        self.lock().browser.clone()
    }

    /// Mints one API Peer and records it; returns its id.
    ///
    /// # Errors
    ///
    /// Surfaces the entropy failure minting the Peer id.
    pub fn publish_api_peer(&self, interactions: Interactions) -> Result<String, String> {
        let id = random_token().map_err(|error| error.message().to_owned())?;
        let peer = Peer::owner(id.clone(), interactions);
        self.lock().api.insert(id.clone(), peer);
        Ok(id)
    }

    /// Looks up a live API Peer (a disposed Peer is absent).
    #[must_use]
    pub fn api_peer(&self, id: &str) -> Option<Peer> {
        let inner = self.lock();
        let peer = inner.api.get(id).filter(|peer| !peer.disposed).cloned();
        drop(inner);
        peer
    }

    /// Admits one API socket: the first claim sets `owns_socket`; a second
    /// claim is `Duplicate`; an absent/disposed Peer is `Unauthenticated`.
    #[must_use]
    pub fn admit_api_socket(&self, id: &str) -> Admission {
        let mut inner = self.lock();
        let verdict = match inner.api.get_mut(id) {
            None => Admission::Unauthenticated,
            Some(peer) if peer.disposed => Admission::Unauthenticated,
            Some(peer) if peer.owns_socket => Admission::Duplicate,
            Some(peer) => {
                peer.owns_socket = true;
                Admission::Admitted(PeerAdmission {
                    peer: peer.clone(),
                    socket_owned: true,
                })
            }
        };
        drop(inner);
        verdict
    }

    /// Releases one API Peer: remove it and mark it disposed. Idempotent.
    pub fn release_api_peer(&self, id: &str) {
        let removed = self.lock().api.remove(id);
        drop(removed);
    }

    /// Whether one API Peer is live (present and not disposed).
    #[must_use]
    pub fn api_peer_live(&self, id: &str) -> bool {
        self.api_peer(id).is_some()
    }
}

#[cfg(test)]
mod tests {
    use super::{Admission, Interactions, PeerTable};

    #[test]
    fn connect_mints_api_peer_and_redirects_to_mux() {
        let table = PeerTable::new().expect("table");
        let id = table
            .publish_api_peer(Interactions::None)
            .expect("mint api peer");
        let peer = table.api_peer(&id).expect("live api peer");
        assert_eq!(peer.principal, "owner");
        assert_eq!(peer.interactions, Interactions::None);
        assert_eq!(
            crate::auth::MUX_PATH,
            "./api/remote.mux",
            "the connect redirect target is the mux route"
        );
    }

    #[test]
    fn connection_admission_owns_one_socket_and_release_disposes() {
        let table = PeerTable::new().expect("table");
        let id = table
            .publish_api_peer(Interactions::Answer)
            .expect("mint api peer");
        let first = table.admit_api_socket(&id);
        assert!(matches!(first, Admission::Admitted(ref admission) if admission.socket_owned));
        assert_eq!(table.admit_api_socket(&id), Admission::Duplicate);
        table.release_api_peer(&id);
        assert!(!table.api_peer_live(&id), "release disposes the peer");
        assert_eq!(table.admit_api_socket(&id), Admission::Unauthenticated);
        // Release is idempotent.
        table.release_api_peer(&id);
    }

    #[test]
    fn interactions_parse_only_two_tokens() {
        assert_eq!(Interactions::parse("answer"), Some(Interactions::Answer));
        assert_eq!(Interactions::parse("none"), Some(Interactions::None));
        assert_eq!(Interactions::parse("bogus"), None);
        assert_eq!(Interactions::Answer.label(), "answer");
        assert_eq!(Interactions::None.label(), "none");
    }
}
