//! Integration tests: the TUI's single-line boot status (the 2026-12-27
//! startup finding). The renderer is sink-agnostic, so a shared buffer
//! pins the exact bytes the terminal would receive: one line refreshed in
//! place, never one line per report, cleared when the boot ends.

use std::io::Write;
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dougong::FiberState;
use fr::boot_progress::{BOOT_STATUS_GRACE, BootProgress, BootSlot, BootSnapshot, TerminalStatus};

const ERASE_LINE: &str = "\r\x1b[2K";

/// A `Write` sink the test reads back.
#[derive(Clone, Default)]
struct SharedBuffer(Arc<Mutex<Vec<u8>>>);

impl SharedBuffer {
    fn bytes(&self) -> Vec<u8> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

impl Write for SharedBuffer {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .extend_from_slice(buf);
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

/// A snapshot of `(row id, state, required)` triples.
fn snapshot(slots: &[(&str, FiberState, bool)]) -> BootSnapshot {
    BootSnapshot {
        elapsed: Duration::ZERO,
        slots: slots
            .iter()
            .map(|(name, state, required)| BootSlot {
                name: (*name).to_owned(),
                state: *state,
                required: *required,
            })
            .collect(),
    }
}

/// A status whose grace already elapsed (the boot is slow).
fn past_grace(width: usize) -> (TerminalStatus<SharedBuffer>, SharedBuffer) {
    let buffer = SharedBuffer::default();
    let status = TerminalStatus::with_started(
        buffer.clone(),
        width,
        Instant::now()
            .checked_sub(BOOT_STATUS_GRACE + Duration::from_secs(1))
            .expect("two and a half seconds in the past exist"),
    );
    (status, buffer)
}

#[test]
fn a_fast_boot_writes_nothing() {
    let buffer = SharedBuffer::default();
    let status = TerminalStatus::new(buffer.clone(), 120);
    // Inside the grace every report is swallowed: a healthy boot never
    // flickers the terminal.
    status.report(&snapshot(&[("agent-loop", FiberState::Loading, true)]));
    status.finish();
    assert!(buffer.bytes().is_empty(), "nothing reaches the terminal");
}

#[test]
fn the_line_refreshes_in_place_and_clears_at_finish() {
    let (status, buffer) = past_grace(160);
    status.report(&snapshot(&[
        ("agent-loop", FiberState::Loading, true),
        ("tui-entry", FiberState::Pending, true),
        ("mcp-webmcp", FiberState::Loading, false),
        ("lsp-stdio", FiberState::Loading, false),
        ("compaction", FiberState::Pending, false),
    ]));
    let first = String::from_utf8(buffer.bytes()).expect("UTF-8 terminal bytes");
    assert_eq!(
        first,
        format!(
            "{ERASE_LINE}fr: starting (2s) · waiting for agent-loop Loading, tui-entry Pending · \
             2 plugins still starting (mcp-webmcp, lsp-stdio)"
        ),
        "one erased line: required rows first, loading rows counted and named, parked rows off"
    );

    // An unchanged line writes nothing (no flicker), and a changed one
    // refreshes in place: the erase sequence precedes it and no newline
    // ever lands.
    status.report(&snapshot(&[
        ("agent-loop", FiberState::Loading, true),
        ("tui-entry", FiberState::Pending, true),
        ("mcp-webmcp", FiberState::Loading, false),
        ("lsp-stdio", FiberState::Loading, false),
        ("compaction", FiberState::Pending, false),
    ]));
    assert_eq!(
        buffer.bytes(),
        first.as_bytes(),
        "an unchanged line is not rewritten"
    );
    status.report(&snapshot(&[
        ("agent-loop", FiberState::Active, true),
        ("tui-entry", FiberState::Active, true),
        ("mcp-webmcp", FiberState::Loading, false),
    ]));
    let second = String::from_utf8(buffer.bytes()).expect("UTF-8 terminal bytes");
    assert!(
        second.ends_with(&format!(
            "{ERASE_LINE}fr: starting (2s) · 1 plugin still starting (mcp-webmcp)"
        )),
        "the refresh erases the previous line first: {second:?}"
    );
    assert!(!second.contains('\n'), "the status never appends lines");

    // finish clears the line once; a second finish writes nothing.
    let before_finish = buffer.bytes().len();
    status.finish();
    let cleared = buffer.bytes();
    assert_eq!(
        &cleared[before_finish..],
        ERASE_LINE.as_bytes(),
        "finish erases the line"
    );
    status.finish();
    assert_eq!(buffer.bytes(), cleared, "finish is idempotent");
}

#[test]
fn a_long_line_truncates_to_the_terminal_width() {
    let (status, buffer) = past_grace(40);
    status.report(&snapshot(&[
        ("agent-loop", FiberState::Loading, true),
        ("mcp-webmcp", FiberState::Loading, false),
        ("lsp-stdio", FiberState::Loading, false),
    ]));
    let text = String::from_utf8(buffer.bytes()).expect("UTF-8 terminal bytes");
    let line = text.strip_prefix(ERASE_LINE).expect("the erase prefix");
    assert!(
        line.chars().count() <= 40,
        "the line never wraps: {} chars",
        line.chars().count()
    );
    assert!(line.ends_with('…'), "a truncated line says so: {line:?}");
}
