//! Background WebSocket clients for the IDE extension channels.
//!
//! One supervisor scans the lock directory every two seconds, spawns one
//! pump thread per live `<port>.lock`, and stops pumps whose lock vanished.
//! Each pump connects to `127.0.0.1:<port>` with the lock's auth header,
//! feeds `selection_changed` notifications into the cache, emits the
//! `ide/selection-changed` kernel event, and retries with a short backoff
//! until stopped. On connection loss it clears only its own port's cache.

use std::collections::{HashMap, HashSet};
use std::net::{SocketAddr, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use fr_host_link::HostLink;
use fr_wire::services::ide;
use serde_json::Value;
use tungstenite::Message;

use crate::lock::{self, DiscoveredLock, LockFile};
use crate::selection::CachedSelection;

/// Lock-directory rescan cadence (new `VSCode` windows appear mid-session).
const LOCK_RESCAN_INTERVAL: Duration = Duration::from_secs(2);

/// Supervisor poll slice (bounded stop latency for removed locks).
const SUPERVISOR_SLICE: Duration = Duration::from_millis(100);

/// Connect timeout for one loopback WebSocket handshake.
const CONNECT_TIMEOUT: Duration = Duration::from_secs(2);

/// Read timeout so a pump observes stop while parked on an idle socket.
const READ_TIMEOUT: Duration = Duration::from_millis(200);

/// Backoff between reconnect attempts on a live lock.
const RECONNECT_DELAY: Duration = Duration::from_millis(500);

/// The plugin-owned client runtime (supervisor thread). Dropping or calling
/// [`Self::shutdown`] stops and joins every worker.
#[derive(Debug)]
pub struct Runtime {
    stop: Arc<AtomicBool>,
    handle: Option<JoinHandle<()>>,
}

impl Runtime {
    /// Spawns the lock-directory supervisor.
    ///
    /// # Errors
    ///
    /// Returns the OS thread-spawn failure when the supervisor cannot start.
    pub fn spawn(cache: Arc<CachedSelection>, link: HostLink) -> Result<Self, std::io::Error> {
        let stop = Arc::new(AtomicBool::new(false));
        let thread_stop = Arc::clone(&stop);
        let handle = std::thread::Builder::new()
            .name("fr-ide:supervisor".to_owned())
            .spawn(move || supervise(&thread_stop, &cache, link))?;
        Ok(Self {
            stop,
            handle: Some(handle),
        })
    }

    /// Signals stop and joins the supervisor (which joins every pump).
    pub fn shutdown(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for Runtime {
    fn drop(&mut self) {
        self.shutdown();
    }
}

/// One live pump owned by the supervisor.
struct Pump {
    stop: Arc<AtomicBool>,
    handle: JoinHandle<()>,
}

/// Supervisor loop: scan, spawn/stop pumps, wait one slice.
fn supervise(stop: &AtomicBool, cache: &Arc<CachedSelection>, link: HostLink) {
    let mut pumps: HashMap<u16, Pump> = HashMap::new();
    let mut last_scan = Instant::now()
        .checked_sub(LOCK_RESCAN_INTERVAL)
        .unwrap_or_else(Instant::now);
    while !stop.load(Ordering::SeqCst) {
        if last_scan.elapsed() >= LOCK_RESCAN_INTERVAL {
            last_scan = Instant::now();
            let discovered = lock::discover_lock_files();
            let mut seen: HashSet<u16> = HashSet::with_capacity(discovered.len());
            for entry in discovered {
                seen.insert(entry.port);
                if pumps.contains_key(&entry.port) {
                    continue;
                }
                if let Some(pump) = spawn_pump(entry, cache, link) {
                    pumps.insert(pump.0, pump.1);
                }
            }
            let removed: Vec<u16> = pumps
                .keys()
                .filter(|port| !seen.contains(port))
                .copied()
                .collect();
            for port in removed {
                if let Some(pump) = pumps.remove(&port) {
                    stop_pump(pump);
                }
            }
            let dead: Vec<u16> = pumps
                .iter()
                .filter(|(_, pump)| pump.handle.is_finished())
                .map(|(port, _)| *port)
                .collect();
            for port in dead {
                if let Some(pump) = pumps.remove(&port) {
                    stop_pump(pump);
                }
            }
        }
        std::thread::park_timeout(SUPERVISOR_SLICE);
    }
    for (_, pump) in pumps {
        stop_pump(pump);
    }
}

/// Stops and joins one pump.
fn stop_pump(pump: Pump) {
    pump.stop.store(true, Ordering::SeqCst);
    let _ = pump.handle.join();
}

/// Spawns one pump thread for a discovered lock.
fn spawn_pump(
    entry: DiscoveredLock,
    cache: &Arc<CachedSelection>,
    link: HostLink,
) -> Option<(u16, Pump)> {
    let port = entry.port;
    let lock = entry.lock;
    let stop = Arc::new(AtomicBool::new(false));
    let thread_stop = Arc::clone(&stop);
    let thread_cache = Arc::clone(cache);
    let handle = std::thread::Builder::new()
        .name(format!("fr-ide:pump-{port}"))
        .spawn(move || pump(&thread_stop, port, &lock, &thread_cache, link))
        .ok()?;
    Some((port, Pump { stop, handle }))
}

/// One connection pump: retries until stopped.
fn pump(stop: &AtomicBool, port: u16, lock: &LockFile, cache: &CachedSelection, link: HostLink) {
    while !stop.load(Ordering::SeqCst) {
        let _ = pump_connection(stop, port, lock, cache, link);
        if cache.clear(port) {
            let _ = link.emit_checked(ide::EVENT_CHANGED, b"{}");
        }
        let deadline = Instant::now() + RECONNECT_DELAY;
        while !stop.load(Ordering::SeqCst) && Instant::now() < deadline {
            std::thread::park_timeout(Duration::from_millis(25));
        }
    }
    if cache.clear(port) {
        let _ = link.emit_checked(ide::EVENT_CHANGED, b"{}");
    }
}

/// One connection's lifetime: connect, read notifications, return on close.
pub(crate) fn pump_connection(
    stop: &AtomicBool,
    port: u16,
    lock: &LockFile,
    cache: &CachedSelection,
    link: HostLink,
) -> Result<(), String> {
    let address = SocketAddr::from(([127, 0, 0, 1], port));
    let stream = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)
        .map_err(|error| format!("connect 127.0.0.1:{port}: {error}"))?;
    let _ = stream.set_read_timeout(Some(READ_TIMEOUT));
    let _ = stream.set_write_timeout(Some(CONNECT_TIMEOUT));
    let uri = format!("ws://127.0.0.1:{port}")
        .parse()
        .map_err(|error| format!("ws url: {error}"))?;
    let request = tungstenite::ClientRequestBuilder::new(uri)
        .with_header(ide::AUTH_HEADER, lock.auth_token.clone());
    let (mut socket, _response) =
        tungstenite::client(request, stream).map_err(|error| error.to_string())?;
    while !stop.load(Ordering::SeqCst) {
        match socket.read() {
            Ok(Message::Text(text)) => {
                handle_text(port, text.as_str(), cache, link);
            }
            Ok(Message::Ping(payload)) => {
                let _ = socket.send(Message::Pong(payload));
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(tungstenite::Error::Io(error))
                if matches!(
                    error.kind(),
                    std::io::ErrorKind::WouldBlock
                        | std::io::ErrorKind::TimedOut
                        | std::io::ErrorKind::Interrupted
                ) => {}
            Err(_) => break,
        }
    }
    if stop.load(Ordering::SeqCst) {
        let _ = socket.close(None);
    }
    Ok(())
}

/// Parses one text frame and updates the cache/event when it is a selection
/// notification.
fn handle_text(port: u16, text: &str, cache: &CachedSelection, link: HostLink) {
    let Ok(document) = serde_json::from_str::<Value>(text) else {
        return;
    };
    if document.get("method").and_then(Value::as_str) != Some(ide::NOTIFICATION_SELECTION_CHANGED) {
        return;
    }
    let Some(params) = document.get("params").cloned() else {
        return;
    };
    let Ok(selection) = serde_json::from_value::<ide::IdeSelection>(params) else {
        return;
    };
    if cache.update(port, selection) {
        let _ = link.emit_checked(ide::EVENT_CHANGED, b"{}");
    }
}
