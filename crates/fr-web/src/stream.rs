// Rust guideline compliant 2026-11-23
//! The listener's connection streams: a plain TCP socket or the same socket
//! under a rustls server session (appendix v3 §3, synchronous `StreamOwned`
//! usage).
//!
//! Timeouts live on the underlying `TcpStream`, so both arms honour them: the
//! listener arms the header budget while reading request heads and the body
//! budget while reading bodies, and a stalled peer is destroyed rather than
//! waited on.

use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::sync::Arc;
use std::time::Duration;

use rustls::{ServerConfig, ServerConnection, StreamOwned};
use tungstenite::protocol::{Role, WebSocket, WebSocketConfig};

/// The RFC6455 seat.
///
/// It completes the upgrade handshake over one accepted connection and hands
/// back the server-side socket (the W1-c mux protocol owns the message loop;
/// W1-a owns negotiation and the frame limits).
#[derive(Debug)]
pub struct WsSeat;

/// One accepted connection stream.
#[derive(Debug)]
pub enum Stream {
    /// A plain HTTP connection.
    Plain(TcpStream),
    /// A TLS connection over the accepted socket.
    Tls(Box<StreamOwned<ServerConnection, TcpStream>>),
}

impl Stream {
    /// Completes a server-side TLS handshake over one accepted socket.
    ///
    /// # Errors
    ///
    /// A handshake failure (an unusable peer hello, a timeout, or an I/O
    /// failure) surfaces the rustls/io diagnostic.
    pub fn accept_tls(
        socket: TcpStream,
        config: Arc<ServerConfig>,
        timeout: Duration,
    ) -> Result<Self, String> {
        socket
            .set_read_timeout(Some(timeout))
            .map_err(|error| format!("tls handshake timeout: {error}"))?;
        socket
            .set_write_timeout(Some(timeout))
            .map_err(|error| format!("tls handshake timeout: {error}"))?;
        let connection =
            ServerConnection::new(config).map_err(|error| format!("tls handshake: {error}"))?;
        let mut stream = StreamOwned::new(connection, socket);
        while stream.conn.is_handshaking() {
            stream
                .conn
                .complete_io(&mut stream.sock)
                .map_err(|error| format!("tls handshake: {error}"))?;
        }
        // The per-request budgets replace the handshake budget.
        stream
            .sock
            .set_read_timeout(None)
            .map_err(|error| format!("tls timeout reset: {error}"))?;
        stream
            .sock
            .set_write_timeout(None)
            .map_err(|error| format!("tls timeout reset: {error}"))?;
        Ok(Self::Tls(Box::new(stream)))
    }

    /// The underlying socket.
    #[must_use]
    pub const fn socket(&self) -> &TcpStream {
        match self {
            Self::Plain(socket) => socket,
            Self::Tls(stream) => &stream.sock,
        }
    }

    /// Arms the read budget (the header body of one request phase).
    pub fn set_read_timeout(&self, timeout: Option<Duration>) {
        let _ = self.socket().set_read_timeout(timeout);
    }

    /// Arms the write budget.
    pub fn set_write_timeout(&self, timeout: Option<Duration>) {
        let _ = self.socket().set_write_timeout(timeout);
    }

    /// Shuts the connection down (the close-out face; idempotent).
    pub fn shutdown(&self) {
        let _ = self.socket().shutdown(Shutdown::Both);
    }

    /// Whether this arm speaks TLS (the listener's protocol face).
    #[must_use]
    pub const fn is_tls(&self) -> bool {
        matches!(self, Self::Tls(_))
    }
}

impl Read for Stream {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        match self {
            Self::Plain(socket) => socket.read(buf),
            Self::Tls(stream) => stream.read(buf),
        }
    }
}

impl Write for Stream {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        match self {
            Self::Plain(socket) => socket.write(buf),
            Self::Tls(stream) => stream.write(buf),
        }
    }

    fn flush(&mut self) -> io::Result<()> {
        match self {
            Self::Plain(socket) => socket.flush(),
            Self::Tls(stream) => stream.flush(),
        }
    }
}

impl WsSeat {
    /// Completes the server-side upgrade handshake.
    ///
    /// The handshake bytes are first parsed with `httparse` (the listener
    /// already bounded them), then tungstenite's server handshake validates the
    /// RFC6455 requirements and writes the `101` reply.
    ///
    /// # Errors
    ///
    /// A malformed or non-upgrade head, or a write failure, surfaces the
    /// diagnostic.
    pub fn accept(
        mut stream: Stream,
        head: Vec<u8>,
        limits: crate::ws::WsLimits,
    ) -> Result<WebSocket<Stream>, String> {
        use tungstenite::handshake::server::{Request, Response};

        let response = {
            // Parse the head into tungstenite's request type so its validator
            // sees exactly the wire bytes.
            let parse_buffer = head;
            if !parse_buffer.ends_with(b"\r\n\r\n") {
                return Err("upgrade head is not terminated".to_owned());
            }
            let mut headers = [httparse::EMPTY_HEADER; 64];
            let mut parsed = httparse::Request::new(&mut headers);
            parsed
                .parse(&parse_buffer)
                .map_err(|error| format!("upgrade head: {error:?}"))?;
            let mut builder = Request::builder().method("GET").uri("/");
            for header in parsed.headers.iter() {
                builder = builder.header(header.name, header.value);
            }
            let request = builder
                .body(())
                .map_err(|error| format!("upgrade head: {error}"))?;
            let response = tungstenite::handshake::server::create_response(&request)
                .map_err(|error| format!("upgrade refused: {error}"))?;
            let (parts, _body) = response.into_parts();
            let response: Response = Response::from_parts(parts, ());
            response
        };
        let mut reply = Vec::new();
        reply.extend_from_slice(b"HTTP/1.1 101 Switching Protocols\r\n");
        for (name, value) in response.headers() {
            reply.extend_from_slice(name.as_str().as_bytes());
            reply.extend_from_slice(b": ");
            reply.extend_from_slice(value.as_bytes());
            reply.extend_from_slice(b"\r\n");
        }
        reply.extend_from_slice(b"\r\n");
        stream
            .write_all(&reply)
            .map_err(|error| format!("upgrade reply: {error}"))?;
        stream
            .flush()
            .map_err(|error| format!("upgrade reply: {error}"))?;
        let config = WebSocketConfig::default()
            .max_frame_size(Some(limits.max_frame_bytes))
            .max_message_size(Some(limits.max_message_bytes));
        Ok(WebSocket::from_raw_socket(
            stream,
            Role::Server,
            Some(config),
        ))
    }
}
