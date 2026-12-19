// Rust guideline compliant 2026-12-19
//! Per-stream capability authentication and authenticated byte transport.
//!
//! dsh authenticates every forwarded stream with TLS-PSK
//! (`PSK-AES256-GCM-SHA384`). Rust's rustls stack has no TLS-PSK cipher and
//! PRD 21 forbids linking OpenSSL, so fr carries the same security
//! properties with a capability-derived handshake plus AES-256-GCM records:
//! the 256-bit capability is delivered only over the authenticated
//! administrative RPC, never as a stream preface; mutual HMAC proofs bind
//! both roles to fresh nonces; and every byte after the handshake travels
//! encrypted and authenticated. A wrong capability or unauthenticated raw
//! bytes never reach the record layer.

use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::time::Duration;

use aes_gcm::aead::{Aead, KeyInit, Payload};
use aes_gcm::{Aes256Gcm, Key, Nonce};
use hkdf::Hkdf;
use hmac::{Hmac, Mac};
use sha2::Sha256;

type HmacSha256 = Hmac<Sha256>;

/// Maximum plaintext bytes carried by one encrypted record.
const MAX_RECORD_PLAINTEXT: usize = 64 * 1024;
/// Handshake nonce length.
const NONCE_LEN: usize = 32;
/// Handshake MAC length.
const MAC_LEN: usize = 32;

/// Decodes a lowercase 64-hex capability into its 32 bytes.
///
/// # Errors
///
/// Returns a message when the spelling or length is invalid.
pub fn decode_capability(capability: &str) -> Result<[u8; 32], String> {
    if capability.len() != 64
        || !capability
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
        return Err("stream capability must be a lowercase 64-hex string".to_owned());
    }
    let nibble = |byte: u8| -> u8 {
        match byte {
            b'0'..=b'9' => byte - b'0',
            b'a'..=b'f' => byte - b'a' + 10,
            _ => 0,
        }
    };
    let raw = capability.as_bytes();
    let mut bytes = [0_u8; 32];
    for index in 0..32 {
        bytes[index] = (nibble(raw[index * 2]) << 4) | nibble(raw[index * 2 + 1]);
    }
    Ok(bytes)
}

fn derive(capability: &[u8; 32], info: &[u8]) -> [u8; 32] {
    let hkdf = Hkdf::<Sha256>::new(Some(b"fr-ssh-stream-v1"), capability);
    let mut out = [0_u8; 32];
    hkdf.expand(info, &mut out)
        .expect("32 bytes is a valid HKDF-SHA256 output length");
    out
}

fn mac(
    handshake_key: &[u8; 32],
    role: &[u8],
    server_nonce: &[u8],
    client_nonce: &[u8],
) -> [u8; 32] {
    let mut mac = <HmacSha256 as Mac>::new_from_slice(handshake_key)
        .expect("HMAC-SHA256 accepts any key length");
    mac.update(role);
    mac.update(server_nonce);
    mac.update(client_nonce);
    mac.finalize().into_bytes().into()
}

fn random_bytes<const N: usize>() -> Result<[u8; N], String> {
    let mut bytes = [0_u8; N];
    getrandom::fill(&mut bytes).map_err(|error| format!("entropy: {error}"))?;
    Ok(bytes)
}

fn constant_time_eq(left: &[u8], right: &[u8]) -> bool {
    if left.len() != right.len() {
        return false;
    }
    let mut difference = 0_u8;
    for (a, b) in left.iter().zip(right) {
        difference |= a ^ b;
    }
    difference == 0
}

fn set_timeouts(stream: &UnixStream, timeout: Duration) -> Result<(), String> {
    stream
        .set_read_timeout(Some(timeout))
        .and_then(|()| stream.set_write_timeout(Some(timeout)))
        .map_err(|error| format!("SSH stream timeout setup failed: {error}"))
}

fn map_io(error: &std::io::Error, context: &str) -> String {
    match error.kind() {
        std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut => {
            format!("SSH stream authentication timed out while {context}")
        }
        _ => error.to_string(),
    }
}

/// Performs the server side of the capability handshake and returns the
/// split secure stream.
///
/// # Errors
///
/// Returns authentication/timeout/transport failures; the caller destroys
/// the raw socket.
pub fn server_handshake(
    stream: &UnixStream,
    capability: &[u8; 32],
    timeout: Duration,
) -> Result<SecureStream, String> {
    set_timeouts(stream, timeout)?;
    let handshake = derive(capability, b"handshake");
    let client_key = derive(capability, b"client");
    let server_key = derive(capability, b"server");
    let server_nonce = random_bytes::<NONCE_LEN>()?;
    let mut writer = stream
        .try_clone()
        .map_err(|error| format!("SSH stream clone failed: {error}"))?;
    writer
        .write_all(&server_nonce)
        .and_then(|()| writer.flush())
        .map_err(|error| format!("SSH stream handshake write failed: {error}"))?;
    let mut reader = stream
        .try_clone()
        .map_err(|error| format!("SSH stream clone failed: {error}"))?;
    let mut proof = [0_u8; NONCE_LEN + MAC_LEN];
    reader
        .read_exact(&mut proof)
        .map_err(|error| map_io(&error, "reading the client proof"))?;
    let client_nonce = &proof[..NONCE_LEN];
    let expected = mac(&handshake, b"fr-ssh-client", &server_nonce, client_nonce);
    if !constant_time_eq(&proof[NONCE_LEN..], &expected) {
        return Err("SSH stream capability authentication failed".to_owned());
    }
    let server_proof = mac(&handshake, b"fr-ssh-server", &server_nonce, client_nonce);
    writer
        .write_all(&server_proof)
        .and_then(|()| writer.flush())
        .map_err(|error| format!("SSH stream handshake write failed: {error}"))?;
    stream
        .set_read_timeout(None)
        .and_then(|()| stream.set_write_timeout(None))
        .map_err(|error| format!("SSH stream timeout clear failed: {error}"))?;
    let read_stream = stream
        .try_clone()
        .map_err(|error| format!("SSH stream clone failed: {error}"))?;
    let write_stream = writer;
    Ok(SecureStream {
        reader: SecureReader::new(read_stream, client_key),
        writer: SecureWriter::new(write_stream, server_key),
    })
}

/// Performs the client side of the capability handshake.
///
/// # Errors
///
/// Returns authentication/timeout/transport failures.
pub fn client_handshake(
    stream: &UnixStream,
    capability: &[u8; 32],
    timeout: Duration,
) -> Result<SecureStream, String> {
    set_timeouts(stream, timeout)?;
    let handshake = derive(capability, b"handshake");
    let client_key = derive(capability, b"client");
    let server_key = derive(capability, b"server");
    let mut reader = stream
        .try_clone()
        .map_err(|error| format!("SSH stream clone failed: {error}"))?;
    let mut server_nonce = [0_u8; NONCE_LEN];
    reader
        .read_exact(&mut server_nonce)
        .map_err(|error| map_io(&error, "reading the server nonce"))?;
    let client_nonce = random_bytes::<NONCE_LEN>()?;
    let proof = mac(&handshake, b"fr-ssh-client", &server_nonce, &client_nonce);
    let mut writer = stream
        .try_clone()
        .map_err(|error| format!("SSH stream clone failed: {error}"))?;
    writer
        .write_all(&client_nonce)
        .and_then(|()| writer.write_all(&proof))
        .and_then(|()| writer.flush())
        .map_err(|error| format!("SSH stream handshake write failed: {error}"))?;
    let mut server_proof = [0_u8; MAC_LEN];
    reader
        .read_exact(&mut server_proof)
        .map_err(|error| map_io(&error, "reading the server proof"))?;
    let expected = mac(&handshake, b"fr-ssh-server", &server_nonce, &client_nonce);
    if !constant_time_eq(&server_proof, &expected) {
        return Err("SSH stream capability authentication failed".to_owned());
    }
    stream
        .set_read_timeout(None)
        .and_then(|()| stream.set_write_timeout(None))
        .map_err(|error| format!("SSH stream timeout clear failed: {error}"))?;
    let read_stream = stream
        .try_clone()
        .map_err(|error| format!("SSH stream clone failed: {error}"))?;
    Ok(SecureStream {
        reader: SecureReader::new(read_stream, server_key),
        writer: SecureWriter::new(writer, client_key),
    })
}

/// Connects one local stream endpoint and authenticates it with its
/// capability.
///
/// # Errors
///
/// Returns connect, timeout or authentication failures.
pub fn connect_client(
    path: &str,
    capability: &str,
    timeout: Duration,
) -> Result<SecureStream, String> {
    let key = decode_capability(capability)?;
    let stream =
        UnixStream::connect(path).map_err(|error| format!("SSH stream connect failed: {error}"))?;
    client_handshake(&stream, &key, timeout)
}

/// An authenticated duplex byte stream split into independent halves.
#[derive(Debug)]
pub struct SecureStream {
    reader: SecureReader,
    writer: SecureWriter,
}

impl SecureStream {
    /// Splits the stream into its read and write halves.
    #[must_use]
    pub fn split(self) -> (SecureReader, SecureWriter) {
        (self.reader, self.writer)
    }

    /// Reads decrypted bytes from the stream.
    ///
    /// # Errors
    ///
    /// Returns transport or authentication failures.
    pub fn read(&mut self, buf: &mut [u8]) -> Result<usize, String> {
        self.reader.read(buf)
    }

    /// Writes plaintext bytes as authenticated records.
    ///
    /// # Errors
    ///
    /// Returns transport or encryption failures.
    pub fn write_all(&mut self, data: &[u8]) -> Result<(), String> {
        self.writer.write_all(data)
    }

    /// Flushes pending writes.
    ///
    /// # Errors
    ///
    /// Returns transport failures.
    pub fn flush(&mut self) -> Result<(), String> {
        self.writer.flush()
    }

    /// Half-closes the write direction.
    ///
    /// # Errors
    ///
    /// Returns transport failures.
    pub fn shutdown_write(&mut self) -> Result<(), String> {
        self.writer.shutdown()
    }
}

impl Read for SecureStream {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        self.reader.read(buf).map_err(std::io::Error::other)
    }
}

impl Write for SecureStream {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.writer
            .write_all(buf)
            .map(|()| buf.len())
            .map_err(std::io::Error::other)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.writer.flush().map_err(std::io::Error::other)
    }
}

/// The reading half of an authenticated stream.
#[derive(Debug)]
pub struct SecureReader {
    stream: UnixStream,
    key: [u8; 32],
    sequence: u64,
    buffer: Vec<u8>,
    position: usize,
    eof: bool,
}

impl SecureReader {
    const fn new(stream: UnixStream, key: [u8; 32]) -> Self {
        Self {
            stream,
            key,
            sequence: 0,
            buffer: Vec::new(),
            position: 0,
            eof: false,
        }
    }

    /// Reads decrypted bytes, returning `0` at EOF.
    ///
    /// # Errors
    ///
    /// Returns transport or authentication failures.
    pub fn read(&mut self, output: &mut [u8]) -> Result<usize, String> {
        if output.is_empty() {
            return Ok(0);
        }
        if self.position >= self.buffer.len() && !self.fill()? {
            return Ok(0);
        }
        let available = self.buffer.len() - self.position;
        let count = available.min(output.len());
        output[..count].copy_from_slice(&self.buffer[self.position..self.position + count]);
        self.position += count;
        Ok(count)
    }

    /// Whether the peer closed its write direction.
    #[must_use]
    pub const fn is_eof(&self) -> bool {
        self.eof
    }

    fn fill(&mut self) -> Result<bool, String> {
        let mut header = [0_u8; 4];
        let mut read = 0;
        while read < 4 {
            match self.stream.read(&mut header[read..]) {
                Ok(0) if read == 0 => {
                    self.eof = true;
                    return Ok(false);
                }
                Ok(0) => return Err("SSH stream ended mid-record".to_owned()),
                Ok(count) => read += count,
                Err(error) if error.kind() == std::io::ErrorKind::Interrupted => {}
                Err(error) => return Err(error.to_string()),
            }
        }
        let len = u32::from_be_bytes(header) as usize;
        if len == 0 || len > MAX_RECORD_PLAINTEXT + 16 {
            return Err("SSH stream record length invalid".to_owned());
        }
        let mut ciphertext = vec![0_u8; len];
        self.stream
            .read_exact(&mut ciphertext)
            .map_err(|error| error.to_string())?;
        let sequence = self.sequence;
        self.sequence = self.sequence.wrapping_add(1);
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.key));
        let mut nonce = [0_u8; 12];
        nonce[4..].copy_from_slice(&sequence.to_be_bytes());
        let aad = record_aad(sequence);
        let plaintext = cipher
            .decrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: &ciphertext,
                    aad: &aad,
                },
            )
            .map_err(|_error| "SSH stream record authentication failed".to_owned())?;
        self.buffer = plaintext;
        self.position = 0;
        Ok(true)
    }
}

impl Read for SecureReader {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        Self::read(self, buf).map_err(std::io::Error::other)
    }
}

/// The writing half of an authenticated stream.
#[derive(Debug)]
pub struct SecureWriter {
    stream: UnixStream,
    key: [u8; 32],
    sequence: u64,
}

impl SecureWriter {
    const fn new(stream: UnixStream, key: [u8; 32]) -> Self {
        Self {
            stream,
            key,
            sequence: 0,
        }
    }

    /// Encrypts and writes one or more authenticated records.
    ///
    /// # Errors
    ///
    /// Returns transport or encryption failures.
    pub fn write_all(&mut self, data: &[u8]) -> Result<(), String> {
        for chunk in data.chunks(MAX_RECORD_PLAINTEXT) {
            self.write_record(chunk)?;
        }
        Ok(())
    }

    fn write_record(&mut self, plaintext: &[u8]) -> Result<(), String> {
        let sequence = self.sequence;
        self.sequence = self.sequence.wrapping_add(1);
        let cipher = Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&self.key));
        let mut nonce = [0_u8; 12];
        nonce[4..].copy_from_slice(&sequence.to_be_bytes());
        let aad = record_aad(sequence);
        let ciphertext = cipher
            .encrypt(
                Nonce::from_slice(&nonce),
                Payload {
                    msg: plaintext,
                    aad: &aad,
                },
            )
            .map_err(|_error| "SSH stream record encryption failed".to_owned())?;
        let len = u32::try_from(ciphertext.len())
            .map_err(|_error| "SSH stream record exceeds the length field".to_owned())?;
        self.stream
            .write_all(&len.to_be_bytes())
            .and_then(|()| self.stream.write_all(&ciphertext))
            .map_err(|error| error.to_string())
    }

    /// Flushes the underlying socket.
    ///
    /// # Errors
    ///
    /// Returns transport failures.
    pub fn flush(&mut self) -> Result<(), String> {
        self.stream.flush().map_err(|error| error.to_string())
    }

    /// Half-closes the write direction.
    ///
    /// # Errors
    ///
    /// Returns transport failures.
    pub fn shutdown(&mut self) -> Result<(), String> {
        self.stream
            .shutdown(std::net::Shutdown::Write)
            .map_err(|error| error.to_string())
    }
}

impl Write for SecureWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.write_all(buf)
            .map(|()| buf.len())
            .map_err(std::io::Error::other)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Self::flush(self).map_err(std::io::Error::other)
    }
}

fn record_aad(sequence: u64) -> [u8; 17] {
    let mut aad = [0_u8; 17];
    aad[..8].copy_from_slice(&sequence.to_be_bytes());
    aad[8] = b'r';
    aad[9] = b'e';
    aad[10] = b'c';
    aad[11] = b'o';
    aad[12] = b'r';
    aad[13] = b'd';
    aad[14] = 0;
    aad[15] = 0;
    aad[16] = 0;
    aad
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::net::UnixListener;

    fn scratch(label: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "fr-ssh-sec-{label}-{}.sock",
            uuid::Uuid::new_v4().simple()
        ))
    }

    #[test]
    fn capability_decoding_rejects_bad_spellings() {
        let good = "0123456789abcdef".repeat(4);
        let bytes = decode_capability(&good).expect("valid capability");
        assert_eq!(bytes[0], 0x01);
        assert_eq!(bytes[1], 0x23);
        let _ = decode_capability(&good.to_uppercase()).unwrap_err();
        let _ = decode_capability("abcd").unwrap_err();
    }

    #[test]
    fn authenticated_stream_roundtrips_and_rejects_wrong_capability() {
        let path = scratch("auth");
        let listener = UnixListener::bind(&path).expect("bind");
        let server_key = [7_u8; 32];
        let wrong_key = [9_u8; 32];
        let server_path = path.clone();
        let server = std::thread::spawn(move || {
            // First connection uses a wrong capability and must fail.
            let (raw, _) = listener.accept().expect("accept wrong");
            let _ = server_handshake(&raw, &server_key, Duration::from_secs(2)).unwrap_err();
            // The legitimate client still connects.
            let (raw, _) = listener.accept().expect("accept legit");
            let stream =
                server_handshake(&raw, &server_key, Duration::from_secs(2)).expect("server auth");
            let (mut reader, mut writer) = stream.split();
            let mut buffer = [0_u8; 16];
            let count = reader.read(&mut buffer).expect("server read");
            writer
                .write_all(&buffer[..count])
                .and_then(|()| {
                    writer.flush()?;
                    writer.shutdown()
                })
                .expect("server echo");
            drop(listener);
            let _ = std::fs::remove_file(&server_path);
        });
        let wrong = UnixStream::connect(&path).expect("connect wrong");
        let _ = client_handshake(&wrong, &wrong_key, Duration::from_secs(2)).unwrap_err();
        let legit = UnixStream::connect(&path).expect("connect legit");
        let stream =
            client_handshake(&legit, &server_key, Duration::from_secs(2)).expect("client auth");
        let (mut reader, mut writer) = stream.split();
        writer.write_all(b"secret").expect("client write");
        writer.flush().expect("flush");
        writer.shutdown().expect("shutdown");
        let mut echoed = [0_u8; 6];
        reader.read_exact(&mut echoed).expect("client read");
        assert_eq!(&echoed, b"secret");
        server.join().expect("server join");
    }

    #[test]
    fn raw_unauthenticated_bytes_never_pass_authentication() {
        let path = scratch("raw");
        let listener = UnixListener::bind(&path).expect("bind");
        let server_path = path.clone();
        let server = std::thread::spawn(move || {
            let (raw, _) = listener.accept().expect("accept");
            let result = server_handshake(&raw, &[3_u8; 32], Duration::from_secs(1));
            drop(listener);
            let _ = std::fs::remove_file(&server_path);
            result.err()
        });
        {
            let mut raw = UnixStream::connect(&path).expect("connect");
            raw.write_all(b"{\"type\":\"request\",\"method\":\"process.start\"}")
                .expect("write raw");
            raw.flush().expect("flush");
        }
        let error = server.join().expect("join").expect("raw bytes reject");
        assert!(
            error.contains("authentication failed")
                || error.contains("disconnected")
                || error.contains("ended mid-record")
                || error.contains("timed out")
                || error.contains("write failed")
                || error.contains("Broken pipe"),
            "unexpected refusal: {error}"
        );
    }
}
