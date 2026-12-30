//! The scripted-HTTP helper shared by every process-level e2e mock.
//!
//! The mocks in this directory answer real `fr` children whose provider
//! client posts a Messages request; the mock then answers from a script.
//! Two facts about that wire are load-dependent rather than stable, and
//! both were reproduced as real failures before the helper existed:
//!
//! - a request body can arrive in several TCP segments, so a single
//!   `read` can stop inside the body and miss the markers below — the
//!   scripted main body is then served to an auxiliary title request and
//!   every later turn shifts by one;
//! - the title face is spelled two ways depending on which provider row
//!   the assembly mounts (`purpose` extension vs the verbatim system
//!   prompt), so a marker check written per file drifts.
//!
//! Keeping one reader and one marker predicate is deliberate: this is a
//! frame-category discriminator, and the repository's rule for those is
//! a single implementation (the 8c/8d mcp lessons).
#![allow(
    dead_code,
    reason = "the helper set is shared by ten e2e binaries; each binary uses a subset"
)]

use std::io::{Read as _, Write as _};
use std::net::TcpStream;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::time::Duration;

/// The 5xx answer the mocks return to an auxiliary title request: its
/// record stays logged, the provider work cancels, and no scripted body
/// is consumed.
pub const TITLE_REJECTION: &str =
    "HTTP/1.1 500 Internal Server Error\r\nContent-Length: 0\r\nConnection: close\r\n\r\n";

/// The two title-face spellings: the `purpose` extension field a
/// purpose-aware assembly serializes, and the verbatim system prompts of
/// the two title providers (`fr-session-title-first-prompt-llm` and
/// `fr-session-title-llm`).
const TITLE_MARKERS: &[&str] = &[
    "\"purpose\":\"session-title\"",
    "Create a concise title for an AI coding-assistant session",
    "Generate the session title from this JSON array",
];

/// Whether one request is an auxiliary title request rather than a
/// scripted conversation turn.
pub fn is_title_request(request: &str) -> bool {
    TITLE_MARKERS.iter().any(|marker| request.contains(marker))
}

/// Reads one HTTP request off an accepted socket: the head plus exactly
/// its `Content-Length` body bytes.
///
/// The socket is put in blocking mode with a read timeout: the listeners
/// here are non-blocking, and a stalled peer must not park the mock
/// thread forever. A request with no `Content-Length` (or a peer that
/// dies mid-frame) yields what arrived before the timeout.
pub fn read_http_request(stream: &mut TcpStream) -> String {
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let mut request = Vec::new();
    let mut chunk = [0_u8; 4096];
    while let Ok(read) = stream.read(&mut chunk) {
        if read == 0 {
            break;
        }
        request.extend_from_slice(&chunk[..read]);
        let text = String::from_utf8_lossy(&request).into_owned();
        let Some(head_end) = text.find("\r\n\r\n") else {
            continue;
        };
        let declared = text[..head_end]
            .lines()
            .find_map(|line| {
                let (name, value) = line.split_once(':')?;
                name.eq_ignore_ascii_case("content-length")
                    .then(|| value.trim().parse::<usize>().ok())?
            })
            .unwrap_or(0);
        if request.len() >= head_end + 4 + declared {
            break;
        }
    }
    String::from_utf8_lossy(&request).into_owned()
}

/// Answers one scripted conversation turn with `body` as an SSE stream.
pub fn answer_scripted(stream: &mut TcpStream, body: &str) {
    let response = format!(
        "HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n{body}"
    );
    let _ = stream.write_all(response.as_bytes());
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

/// Whether one request is the `DeepSeek` `/models` listing request.
pub fn is_model_listing_request(request: &str) -> bool {
    request.lines().next().is_some_and(|line| {
        line.starts_with("GET ")
            && line
                .split_whitespace()
                .nth(1)
                .is_some_and(|path| path.ends_with("/models"))
    })
}

/// Answers a listing request without consuming a scripted conversation body
/// (the route keeps its bundled catalog).
pub fn answer_model_listing(stream: &mut TcpStream) {
    let _ = stream
        .write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

/// Answers one request with the title rejection.
pub fn answer_title_rejection(stream: &mut TcpStream) {
    let _ = stream.write_all(TITLE_REJECTION.as_bytes());
    let _ = stream.shutdown(std::net::Shutdown::Both);
}

/// Acquires one process-level e2e gate.
///
/// A panicked test poisons its gate, and the default `expect` would then
/// turn every later test in the binary into a `PoisonError` failure — one
/// real failure reported as five, hiding the actual surface. The gate
/// guards nothing but test serialisation, so the poisoned guard is the
/// correct value to hand out.
pub fn e2e_gate(gate: &'static Mutex<()>) -> MutexGuard<'static, ()> {
    gate.lock().unwrap_or_else(PoisonError::into_inner)
}
