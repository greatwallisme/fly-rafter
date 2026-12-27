//! Integration tests: the TUI's single-line boot status (the 2026-12-27
//! startup finding). The renderer is sink-agnostic, so a shared buffer
//! pins the exact bytes the terminal would receive: one line refreshed in
//! place, never one line per report, cleared when the boot ends.

use std::io::Write;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::{Duration, Instant};

use dougong::FiberState;
use fr::boot_progress::{
    BOOT_STATUS_GRACE, BootProgress, BootProgressHandle, BootSlot, BootSnapshot, FinishOnDrop,
    TerminalStatus,
};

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

/// The conservative display width the renderer sizes by: every non-ASCII
/// character (`·`, `…`) draws two columns on a CJK-configured terminal.
fn display_width(text: &str) -> usize {
    text.chars()
        .map(|character| if character.is_ascii() { 1 } else { 2 })
        .sum()
}

/// The `·` separators and the `…` are East-Asian Ambiguous: a line sized
/// by code points fits a Western terminal and wraps on a CJK one, and the
/// wrapped row survives the carriage-return refresh. The line is sized
/// by display columns instead, so it never wraps on either.
#[test]
fn a_long_line_never_wraps_on_an_ambiguous_width_terminal() {
    let (status, buffer) = past_grace(40);
    status.report(&snapshot(&[
        ("agent-loop", FiberState::Loading, true),
        ("mcp-webmcp", FiberState::Loading, false),
        ("lsp-stdio", FiberState::Loading, false),
    ]));
    let text = String::from_utf8(buffer.bytes()).expect("UTF-8 terminal bytes");
    let line = text.strip_prefix(ERASE_LINE).expect("the erase prefix");
    assert!(
        line.contains(" · ") && line.ends_with('…'),
        "the truncated line still carries an ambiguous-width separator and ellipsis: {line:?}"
    );
    assert!(
        display_width(line) <= 40,
        "the line fits 40 columns where `·` and `…` draw two wide: {} columns",
        display_width(line)
    );
}

/// A sink that fails its first writes (a torn-down pty answering EIO).
struct FlakySink {
    buffer: SharedBuffer,
    failures_left: Mutex<usize>,
    writes: AtomicUsize,
}

impl Write for FlakySink {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.writes.fetch_add(1, Ordering::SeqCst);
        let mut left = self
            .failures_left
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        if *left > 0 {
            *left -= 1;
            return Err(std::io::Error::other("scripted EIO (the pty is gone)"));
        }
        drop(left);
        self.buffer.write(buf)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.buffer.flush()
    }
}

/// A failed terminal write is not mistaken for a displayed line: the
/// failure is named once on the diagnostic sink, the text is not cached
/// as written (the next report writes it again), and `finish` still
/// erases what eventually landed.
#[test]
fn a_failed_write_is_not_cached_as_displayed_and_is_named_once() {
    let buffer = SharedBuffer::default();
    let sink = FlakySink {
        buffer: buffer.clone(),
        failures_left: Mutex::new(1),
        writes: AtomicUsize::new(0),
    };
    let status = TerminalStatus::with_started(
        sink,
        120,
        Instant::now()
            .checked_sub(BOOT_STATUS_GRACE + Duration::from_secs(1))
            .expect("two and a half seconds in the past exist"),
    );
    let snap = snapshot(&[("agent-loop", FiberState::Loading, true)]);
    status.report(&snap);
    assert!(
        status.write_failure_reported(),
        "the failed write is named on the diagnostic sink"
    );
    assert!(buffer.bytes().is_empty(), "nothing reached the terminal");
    // The same text again: written, not short-circuited as unchanged.
    status.report(&snap);
    let text = String::from_utf8(buffer.bytes()).expect("UTF-8 terminal bytes");
    assert!(
        text.ends_with("fr: starting (2s) · waiting for agent-loop Loading"),
        "the retried report lands the line: {text:?}"
    );
    status.finish();
    assert!(
        buffer.bytes().ends_with(ERASE_LINE.as_bytes()),
        "finish erases the line that landed"
    );
}

/// Records `finish` calls.
#[derive(Default)]
struct FinishCounter(AtomicUsize);

impl BootProgress for FinishCounter {
    fn report(&self, _snapshot: &BootSnapshot) {}

    fn finish(&self) {
        self.0.fetch_add(1, Ordering::SeqCst);
    }
}

/// The guard finishes an observer the join never got to finish — a boot
/// future dropped mid-join by a shutdown signal, or a stage failing
/// closed before the join — exactly once, and leaves the finish to the
/// join's runner once disarmed (the `host_boot` tests pin both exits on
/// a real boot).
#[test]
fn the_finish_guard_finishes_once_on_drop_and_not_when_disarmed() {
    let counter = Arc::new(FinishCounter::default());
    let progress = Arc::clone(&counter) as BootProgressHandle;
    {
        let guard = FinishOnDrop::arm(&progress);
        assert!(
            format!("{guard:?}").contains("armed: true"),
            "the guard's debug face says it is armed"
        );
    }
    assert_eq!(
        counter.0.load(Ordering::SeqCst),
        1,
        "a dropped armed guard finishes the observer"
    );
    let mut guard = FinishOnDrop::arm(&progress);
    guard.disarm();
    drop(guard);
    assert_eq!(
        counter.0.load(Ordering::SeqCst),
        1,
        "a disarmed guard leaves the finish to the join's runner"
    );
}
