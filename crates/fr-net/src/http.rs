//! The fr-net `Fetch` transport contract (dsh `fetch?: typeof fetch` seam
//! shape) and the production ureq backend (Q69-B carrier; 2026-10-27
//! Q77-A plugin home: the workspace's single ureq site).
//!
//! Callers classify outcomes; the seam carries transport failures
//! verbatim from the HTTP layer (dsh `fetch` throws a `TypeError` whose
//! text the adapter never surfaces — the adapter and Files client wrap
//! with their own TRANSPORT messages). Redirect handling mirrors dsh's
//! `redirect: 'error'`: the production backend refuses to follow and the
//! seam turns a 3xx into a transport failure. Abort responsiveness has
//! read-window granularity (the same nature as dsh's undici, where an
//! abort landing on an in-flight body read leaves the error dropped and
//! the deadline settles the demand).

use std::io::Read;
use std::time::Duration;

/// One transport-level failure; classification happens above the seam.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TransportError {
    message: String,
    /// Whether the failure is a configured timeout leg (the caller's
    /// deadline, not a connection death): the fetch-send leg records it
    /// here because the error payload the callers see is the message
    /// text alone.
    timeout: bool,
}

impl TransportError {
    fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            timeout: false,
        }
    }

    fn timeout(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            timeout: true,
        }
    }

    /// The failure description (internal; never surfaced verbatim).
    #[must_use]
    pub fn message(&self) -> &str {
        &self.message
    }

    /// Whether this failure is a configured timeout leg (the caller's
    /// deadline) rather than a connection-level death.
    #[must_use]
    pub const fn is_timeout(&self) -> bool {
        self.timeout
    }
}

impl std::fmt::Display for TransportError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for TransportError {}

/// The request methods the provider uses (dsh `fetch` calls: POST
/// /messages, POST /files, GET/DELETE /files/:id).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HttpMethod {
    /// GET.
    Get,
    /// POST.
    Post,
    /// DELETE.
    Delete,
}

impl HttpMethod {
    /// The wire method spelling.
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Get => "GET",
            Self::Post => "POST",
            Self::Delete => "DELETE",
        }
    }
}

/// One outbound request (dsh `RequestInit`: method, headers in insertion
/// order, optional body bytes).
#[derive(Debug, Clone)]
pub struct HttpRequest {
    /// Request method.
    pub method: HttpMethod,
    /// Absolute URL.
    pub url: String,
    /// Headers in the caller's insertion order.
    pub headers: Vec<(String, String)>,
    /// Body bytes, when the method carries one.
    pub body: Option<Vec<u8>>,
}

/// One inbound response (dsh `Response`: status, headers, body). The
/// body is always an incremental reader: consumers that want the whole
/// payload read it to end, and the SSE face consumes it chunk by chunk.
pub struct HttpResponse {
    /// HTTP status code.
    pub status: u16,
    /// Response headers (lower-cased names as received).
    pub headers: Vec<(String, String)>,
    /// The incremental body reader (bounded by the per-read window).
    pub body: Box<dyn Read + Send>,
}

impl std::fmt::Debug for HttpResponse {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("HttpResponse")
            .field("status", &self.status)
            .field("headers", &self.headers)
            .finish_non_exhaustive()
    }
}

impl HttpResponse {
    /// The first header value for one lower-cased name (dsh
    /// `headers.get(name)`; the lookup the transport classifier injects).
    #[must_use]
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(header, _)| header.eq_ignore_ascii_case(name))
            .map(|(_, value)| value.as_str())
    }
}

/// The transport seam (dsh `fetch?: typeof fetch`): every provider HTTP
/// call goes through one implementation, and tests inject recorded
/// responses.
pub trait Fetch: Send + Sync {
    /// Execute one request.
    ///
    /// # Errors
    ///
    /// [`TransportError`] for any connection, timeout, or refused-redirect
    /// failure.
    fn fetch(&self, request: HttpRequest) -> Result<HttpResponse, TransportError>;
}

/// Whether one status is a redirect the production backend refuses (dsh
/// `redirect: 'error'`).
#[must_use]
pub fn is_refused_redirect(status: u16) -> bool {
    (300..400).contains(&status)
}

/// Whether one body-read failure is the per-read window's timeout.
///
/// The read leg of the caller's deadline, not a transport death: ureq
/// maps the socket's `TimedOut`/`WouldBlock` onto `Error::Timeout` and
/// wraps that into the io error the body reader carries, so both the
/// wrapped payload and the bare kinds classify.
#[must_use]
pub fn is_read_window_timeout(error: &std::io::Error) -> bool {
    if error.kind() == std::io::ErrorKind::TimedOut
        || error.kind() == std::io::ErrorKind::WouldBlock
    {
        return true;
    }
    error
        .get_ref()
        .and_then(|payload| payload.downcast_ref::<ureq::Error>())
        .is_some_and(|ureq_error| matches!(ureq_error, ureq::Error::Timeout(_)))
}

/// The production backend (Q69-B): ureq with rustls, redirects refused,
/// and a per-read window so blocking reads re-check the deadline signal
/// at bounded granularity.
#[derive(Debug)]
pub struct UreqFetch {
    agent: ureq::Agent,
}

impl UreqFetch {
    /// Build the backend: no redirects (dsh `redirect: 'error'`) and a
    /// 10s connect timeout (undici's default). No per-read window by
    /// default: ureq implements `timeout_per_read` as a hard socket
    /// read deadline per read call, so any default window kills SSE
    /// streams whose inter-chunk gaps exceed it (real providers pause
    /// for seconds mid-thinking; the LLM seam's idle watchdog is the
    /// correct idle bound). Consumers with per-hop deadlines (the
    /// web-fetch tool) pass an explicit window via
    /// [`Self::with_read_window`].
    #[must_use]
    pub fn new() -> Self {
        Self::with_read_window(None)
    }

    /// Build the backend with an explicit read window (the web-fetch
    /// provider passes each hop's remaining deadline as the window, so a
    /// stalled read surfaces at the deadline instead of the default).
    #[must_use]
    pub fn with_read_window(window: Option<Duration>) -> Self {
        let config = Self::config(window);
        Self {
            agent: ureq::Agent::new_with_config(config),
        }
    }

    /// The shared agent configuration: statuses are data, never errors
    /// (ureq's `http_status_as_error` defaults to `true`, which would
    /// collapse every 4xx/5xx into a transport failure and strip the
    /// status the callers classify on — dsh's `fetch` returns the
    /// `Response` for any status).
    fn config(window: Option<Duration>) -> ureq::config::Config {
        ureq::Agent::config_builder()
            .max_redirects(0)
            .http_status_as_error(false)
            .timeout_connect(Some(Duration::from_secs(10)))
            .timeout_per_read(window)
            .build()
    }

    /// The default backend behind every [`Fetch`] injection point.
    #[must_use]
    pub fn shared() -> &'static Self {
        static BACKEND: std::sync::OnceLock<UreqFetch> = std::sync::OnceLock::new();
        BACKEND.get_or_init(Self::new)
    }

    /// Build one pinned transport: a per-request agent whose resolver
    /// serves only the validated address set (dsh `requestPinned`; the
    /// agent is this request's own because pinning is how this package
    /// refuses a DNS answer that changes between validation and
    /// connection, and it may not apply process-wide). The caller passes
    /// the read window explicitly — the web-fetch provider passes each
    /// hop's remaining deadline.
    ///
    /// The window is a required argument on purpose: a window-less
    /// constructor invited callers into an unbounded read (no read
    /// timeout, no total limit), and the production caller
    /// (`web_fetch_http`) always passes the hop's remaining deadline
    /// (foundation.md item 6).
    #[must_use]
    pub fn pinned_with_read_window(
        addresses: Vec<std::net::IpAddr>,
        window: Option<Duration>,
    ) -> Self {
        let config = Self::config(window);
        Self {
            agent: ureq::Agent::with_parts(
                config,
                ureq::unversioned::transport::DefaultConnector::default(),
                crate::pinned::PinnedResolver::new(addresses),
            ),
        }
    }

    fn send(
        &self,
        request: HttpRequest,
    ) -> Result<ureq::http::Response<ureq::Body>, TransportError> {
        // ureq 3 types the call by body presence: only POST carries a
        // body in this provider (dsh sends bodies on POST alone too).
        let response = match (request.method, request.body) {
            (HttpMethod::Post, Some(body)) => {
                let mut call = self.agent.post(&request.url);
                for (name, value) in &request.headers {
                    call = call.header(name, value);
                }
                call.send(&*body)
            }
            (HttpMethod::Post, None) => {
                let mut call = self.agent.post(&request.url);
                for (name, value) in &request.headers {
                    call = call.header(name, value);
                }
                call.send(&[][..])
            }
            (HttpMethod::Get | HttpMethod::Delete, None) => {
                let mut call = match request.method {
                    HttpMethod::Get => self.agent.get(&request.url),
                    _ => self.agent.delete(&request.url),
                };
                for (name, value) in &request.headers {
                    call = call.header(name, value);
                }
                call.call()
            }
            (HttpMethod::Get | HttpMethod::Delete, Some(_)) => {
                // A body on a method that cannot carry one is a caller bug, but
                // the diagnostic must still name it: a bare string here is the
                // same unactionable text the ureq failure path was fixed to
                // stop emitting.
                return Err(TransportError::new(
                    "HTTP request failed: a GET/DELETE request cannot carry a body",
                ));
            }
        }
        .map_err(|error| {
            // The ureq detail must survive: a bare "HTTP request failed"
            // made every reproduction unreproducible (a five-run
            // isolation on this very test could not name the cause).
            // A configured timeout leg (any phase the caller's window or
            // budget bounds) is recorded as such, so deadline callers
            // can keep a slow endpoint alive instead of treating the
            // budget as a death signal.
            if matches!(error, ureq::Error::Timeout(_)) {
                TransportError::timeout(format!("HTTP request failed: {error}"))
            } else {
                TransportError::new(format!("HTTP request failed: {error}"))
            }
        })?;
        Ok(response)
    }
}

impl Default for UreqFetch {
    fn default() -> Self {
        Self::new()
    }
}

impl UreqFetch {
    /// Execute one request without the redirect-status refusal: a 3xx
    /// response returns as a response (the web-fetch provider's manual
    /// same-origin redirect loop reads the `Location` header itself;
    /// the band split mirrors dsh `redirect: 'manual'` vs `'error'`).
    ///
    /// # Errors
    ///
    /// [`TransportError`] for connection failures.
    pub fn fetch_raw(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        let response = self.send(request)?;
        let status = response.status().as_u16();
        let headers = response
            .headers()
            .iter()
            .map(|(name, value)| {
                (
                    name.as_str().to_owned(),
                    // HTTP/1.1 header values allow obs-text (0x80-0xFF): a
                    // Latin-1 Content-Disposition filename is legal wire
                    // data. `to_str().unwrap_or("")` collapsed such a value
                    // to the empty string, making an existing header read
                    // as absent-with-empty-value; the lossy decode keeps
                    // every byte visible (the gate finding, foundation.md
                    // item 5).
                    String::from_utf8_lossy(value.as_bytes()).into_owned(),
                )
            })
            .collect();
        Ok(HttpResponse {
            status,
            headers,
            body: Box::new(response.into_body().into_reader()),
        })
    }
}

impl Fetch for UreqFetch {
    fn fetch(&self, request: HttpRequest) -> Result<HttpResponse, TransportError> {
        let response = self.fetch_raw(request)?;
        if is_refused_redirect(response.status) {
            return Err(TransportError::new("HTTP redirect refused"));
        }
        Ok(response)
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Write as _;

    /// The refused band is exactly 3xx; 2xx and 4xx stay responses.
    #[test]
    fn refused_redirect_band_pins_redirect_error() {
        assert!(!is_refused_redirect(200));
        assert!(!is_refused_redirect(299));
        assert!(is_refused_redirect(300));
        assert!(is_refused_redirect(399));
        assert!(!is_refused_redirect(400));
    }

    /// Header lookup is case-insensitive with first-match semantics.
    #[test]
    fn header_lookup_pins_case_insensitivity() {
        let response = HttpResponse {
            status: 200,
            headers: vec![
                ("retry-after".to_owned(), "3".to_owned()),
                ("Request-Id".to_owned(), "req_1".to_owned()),
            ],
            body: Box::new(std::io::empty()),
        };
        assert_eq!(response.header("retry-after"), Some("3"));
        assert_eq!(response.header("Retry-After"), Some("3"));
        assert_eq!(response.header("request-id"), Some("req_1"));
        assert_eq!(response.header("x-absent"), None);
    }

    /// Reads one request head off an accepted socket (up to the blank
    /// line). The loopback tests classify by the request line, so a
    /// segmented head must be reassembled before matching.
    fn read_request_head(socket: &mut std::net::TcpStream) -> String {
        let mut buf = Vec::new();
        let mut chunk = [0_u8; 1024];
        while let Ok(read) = std::io::Read::read(socket, &mut chunk) {
            if read == 0 {
                break;
            }
            buf.extend_from_slice(&chunk[..read]);
            if buf.windows(4).any(|window| window == b"\r\n\r\n") {
                break;
            }
        }
        String::from_utf8_lossy(&buf).into_owned()
    }

    /// The production backend walks the full ureq path against a local
    /// loopback server: status, headers, body bytes, and the refused
    /// redirect mapping all hold on real sockets.
    #[test]
    fn ureq_backend_pins_loopback_roundtrip_and_redirect_refusal() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for request in server.incoming() {
                let mut socket = request.unwrap();
                // Read the whole request head, not one `read`: a segmented
                // head under load would miss the path marker below, serve
                // the wrong response, and make the client report a
                // truncated body — a load-dependent failure that looked
                // like a flaky backend (the 8p mock-reader lesson).
                let text = read_request_head(&mut socket);
                // This fixture answers once per socket and then drops it,
                // so every response says `Connection: close`: leaving the
                // close implicit let a shared pool keep the connection and
                // reuse it after the peer had gone, which surfaced as a
                // transport error indistinguishable from a backend flake.
                let response = if text.contains("GET /moved") {
                    "HTTP/1.1 302 Found\r\nLocation: /there\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                } else if text.contains("GET /missing") {
                    "HTTP/1.1 404 Not Found\r\nContent-Type: application/json\r\nContent-Length: 11\r\nConnection: close\r\n\r\nnot found!!"
                } else {
                    "HTTP/1.1 200 OK\r\nRetry-After: 3\r\nContent-Type: text/plain\r\nContent-Length: 5\r\nConnection: close\r\n\r\nhello"
                };
                socket.write_all(response.as_bytes()).unwrap();
            }
        });

        let fetch = UreqFetch::new();
        let mut ok = fetch
            .fetch(HttpRequest {
                method: HttpMethod::Get,
                url: format!("http://127.0.0.1:{port}/hello"),
                headers: Vec::new(),
                body: None,
            })
            .unwrap();
        assert_eq!(ok.status, 200);
        assert_eq!(ok.header("retry-after"), Some("3"));
        let mut body = String::new();
        ok.body.read_to_string(&mut body).unwrap();
        assert_eq!(body, "hello");

        // A 4xx is a response, not a transport failure: callers
        // classify statuses (dsh fetch returns the Response for any
        // status; ureq's status-as-error default stays off).
        let mut missing = fetch
            .fetch(HttpRequest {
                method: HttpMethod::Get,
                url: format!("http://127.0.0.1:{port}/missing"),
                headers: Vec::new(),
                body: None,
            })
            .unwrap();
        assert_eq!(missing.status, 404);
        let mut body = String::new();
        missing.body.read_to_string(&mut body).unwrap();
        assert_eq!(body, "not found!!");

        let redirect = fetch
            .fetch(HttpRequest {
                method: HttpMethod::Get,
                url: format!("http://127.0.1:{port}/moved"),
                headers: Vec::new(),
                body: None,
            })
            .unwrap_err();
        assert_eq!(redirect.message(), "HTTP redirect refused");
    }

    /// An obs-text header value survives the transport: HTTP/1.1 values
    /// may carry raw bytes (0x80-0xFF, e.g. a Latin-1 Content-Disposition
    /// filename). The former `to_str().unwrap_or("")` collapsed such a
    /// value to the empty string; the lossy decode keeps every byte
    /// visible (foundation.md item 5).
    #[test]
    fn obs_text_header_values_survive_the_transport() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for request in server.incoming() {
                let mut socket = request.unwrap();
                let mut buf = [0u8; 1024];
                let _read = std::io::Read::read(&mut socket, &mut buf).unwrap_or(0);
                // Latin-1 "café" in Content-Disposition: the é is 0xE9,
                // an obs-text byte `HeaderValue::to_str` refuses.
                let mut head =
                    b"HTTP/1.1 200 OK\r\nContent-Disposition: attachment; filename=caf\xe9.txt\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
                        .to_vec();
                socket.write_all(&head).unwrap();
                head.clear();
            }
        });
        let response = UreqFetch::new()
            .fetch_raw(HttpRequest {
                method: HttpMethod::Get,
                url: format!("http://127.0.0.1:{port}/disposition"),
                headers: Vec::new(),
                body: None,
            })
            .unwrap_or_else(|error| panic!("fetch: {}", error.message()));
        let value = response
            .header("content-disposition")
            .unwrap_or_else(|| panic!("the obs-text header must survive"));
        assert!(
            value.contains("filename=caf\u{fffd}.txt"),
            "the lossy decode keeps the obs-text byte visible (as U+FFFD): {value:?}"
        );
        assert!(
            !value.is_empty(),
            "an existing header must not read as the empty string: {value:?}"
        );
    }

    /// A transport failure names its underlying reason.
    ///
    /// The bare "HTTP request failed" made this very test's intermittent
    /// failure indistinguishable from a backend flake: five isolated runs
    /// could not name the cause. A refused connection must therefore carry
    /// the ureq detail, so the next reproduction is diagnosable in one run.
    #[test]
    fn a_transport_failure_keeps_the_underlying_reason() {
        // A port with no listener: the connection is refused.
        let dead = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = dead.local_addr().unwrap().port();
        drop(dead);
        let error = UreqFetch::new()
            .fetch(HttpRequest {
                method: HttpMethod::Get,
                url: format!("http://127.0.0.1:{port}/nothing"),
                headers: Vec::new(),
                body: None,
            })
            .map_or_else(|error| error, |_response| panic!("a dead port must refuse"));
        assert!(
            error.message().starts_with("HTTP request failed: "),
            "the refusal keeps the ureq detail: {}",
            error.message()
        );
        assert!(
            error.message().len() > "HTTP request failed: ".len(),
            "the message is not empty after the prefix: {}",
            error.message()
        );
    }

    /// SSE streams with real-provider inter-chunk gaps survive the
    /// default backend: ureq's `timeout_per_read` is a hard per-read
    /// socket deadline, so any default window kills streams whose gaps
    /// exceed it (the 200ms default died on TTFT/thinking pauses; the
    /// 2026-11-08 real-LLM smoke). Three 400ms gaps must not abort the
    /// body read.
    #[test]
    fn default_backend_tolerates_slow_sse_gaps() {
        let server = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = server.local_addr().unwrap().port();
        std::thread::spawn(move || {
            for request in server.incoming() {
                let mut socket = request.unwrap();
                let mut buf = [0u8; 1024];
                let read = std::io::Read::read(&mut socket, &mut buf).unwrap_or(0);
                let _ = String::from_utf8_lossy(&buf[..read]);
                socket
                    .write_all(
                        b"HTTP/1.1 200 OK\r\nContent-Type: text/event-stream\r\nConnection: close\r\n\r\n",
                    )
                    .unwrap();
                for event in [
                    "data: {\"n\":1}\n\n",
                    "data: {\"n\":2}\n\n",
                    "data: {\"n\":3}\n\n",
                ] {
                    socket.write_all(event.as_bytes()).unwrap();
                    socket.flush().unwrap();
                    std::thread::sleep(std::time::Duration::from_millis(400));
                }
            }
        });

        let fetch = UreqFetch::new();
        let mut response = fetch
            .fetch(HttpRequest {
                method: HttpMethod::Get,
                url: format!("http://127.0.0.1:{port}/stream"),
                headers: Vec::new(),
                body: None,
            })
            .unwrap();
        assert_eq!(response.status, 200);
        let mut body = String::new();
        response.body.read_to_string(&mut body).unwrap();
        assert!(
            body.contains("{\"n\":1}") && body.contains("{\"n\":2}") && body.contains("{\"n\":3}"),
            "the gap-separated SSE body survives: {body}"
        );
    }
}
