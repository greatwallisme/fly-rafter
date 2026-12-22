// Rust guideline compliant 2026-12-17
//! Terminal capability sequences (parity G-21): OSC 8 hyperlinks, OSC 133
//! semantic prompt/command markers, OSC 9;4 progress reports and the
//! OSC 4/10/11/2031 colour query used to resolve the auto theme.

use std::io::Write as _;
#[cfg(unix)]
use std::os::fd::AsRawFd as _;

/// The OSC 133 prompt-start marker.
pub const OSC133_PROMPT_START: &str = "\x1b]133;A\x07";
/// The OSC 133 prompt-end / command-start marker.
pub const OSC133_PROMPT_END: &str = "\x1b]133;B\x07";
/// The OSC 133 command-output-start marker.
pub const OSC133_OUTPUT_START: &str = "\x1b]133;C\x07";
/// The OSC 133 command-output-end marker.
pub const OSC133_OUTPUT_END: &str = "\x1b]133;D\x07";
/// The idle-prompt transition marker sequence (output end + new prompt).
pub const OSC133_READY: &str = "\x1b]133;D\x07\x1b]133;A\x07\x1b]133;B\x07";
/// The initial idle prompt marker sequence.
pub const OSC133_IDLE: &str = "\x1b]133;A\x07\x1b]133;B\x07";
/// The running transition marker sequence.
pub const OSC133_RUNNING: &str = "\x1b]133;C\x07";

/// The OSC query asking for foreground (10), background (11), palette entries
/// (4;0..15) and the colour-scheme hint (2031).
pub const COLOR_QUERY: &str = concat!(
    "\x1b]10;?\x07\x1b]11;?\x07",
    "\x1b]4;0;?\x07\x1b]4;1;?\x07\x1b]4;2;?\x07\x1b]4;3;?\x07",
    "\x1b]4;4;?\x07\x1b]4;5;?\x07\x1b]4;6;?\x07\x1b]4;7;?\x07",
    "\x1b]4;8;?\x07\x1b]4;9;?\x07\x1b]4;10;?\x07\x1b]4;11;?\x07",
    "\x1b]4;12;?\x07\x1b]4;13;?\x07\x1b]4;14;?\x07\x1b]4;15;?\x07",
    "\x1b]2031;?\x07"
);

/// The DECRQSS probe asking the terminal to echo the RGB background it
/// actually applied.
///
/// Terminals without 24-bit support (Apple Terminal, and multiplexers merely
/// forwarding its sequences) drop or garble the `48;2` subparameters; the
/// report then lacks `48:2`/`48;2`.
pub const TRUE_COLOR_QUERY: &str = "\x1b[48;2;1;2;3m\x1bP$qm\x1b\\\x1b[0m";

/// Whether a DECRQSS (`$r ... ST`) report echoes an RGB background.
#[must_use]
pub fn decrqss_reply_supports_rgb(bytes: &[u8]) -> bool {
    let Some(start) = bytes.windows(2).position(|window| window == b"$r") else {
        return false;
    };
    let payload = &bytes[start + 2..];
    let payload = payload
        .windows(2)
        .position(|window| window == b"\x1b\\")
        .map_or(payload, |end| &payload[..end]);
    payload
        .windows(4)
        .any(|window| window == b"48:2" || window == b"48;2")
}

/// The terminal colours learned from the OSC 4/10/11/2031 query responses.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TerminalColors {
    /// Default foreground RGB.
    pub fg: Option<(u8, u8, u8)>,
    /// Default background RGB.
    pub bg: Option<(u8, u8, u8)>,
    /// Palette entries reported through OSC 4 (index, RGB).
    pub palette: Vec<(u8, (u8, u8, u8))>,
    /// Colour-scheme hint: `Some(true)` means dark, `Some(false)` light.
    pub dark: Option<bool>,
}

/// Strips terminal control bytes from an OSC 8 payload so untrusted model or
/// tool output cannot terminate the hyperlink early and inject its own escape
/// sequences.
fn osc8_safe(text: &str) -> String {
    text.chars().filter(|ch| !ch.is_control()).collect()
}

/// Wraps one label in an OSC 8 hyperlink pointing at `url`.
#[must_use]
pub fn osc8_link(url: &str, label: &str) -> String {
    let url = osc8_safe(url);
    let label = osc8_safe(label);
    format!("\x1b]8;;{url}\x1b\\{label}\x1b]8;;\x1b\\")
}

fn find_url_start(text: &str) -> Option<usize> {
    let https = text.find("https://");
    let http = text.find("http://");
    match (https, http) {
        (Some(a), Some(b)) => Some(a.min(b)),
        (Some(a), None) | (None, Some(a)) => Some(a),
        (None, None) => None,
    }
}

/// Wraps every bare `http(s)://` URL in `text` with OSC 8 hyperlinks (used by
/// the exit transcript, which writes raw terminal bytes after restoring the
/// screen).
#[must_use]
pub fn osc8_linkify(text: &str) -> String {
    let clean: String = text
        .chars()
        .filter(|ch| !ch.is_control() || matches!(ch, '\n' | '\t'))
        .collect();
    let mut out = String::with_capacity(clean.len());
    let mut rest = clean.as_str();
    while let Some(index) = find_url_start(rest) {
        out.push_str(&rest[..index]);
        let after = &rest[index..];
        let mut end = after
            .find(|ch: char| {
                ch.is_control()
                    || ch.is_whitespace()
                    || matches!(ch, ')' | ']' | '>' | '"' | '\'' | '<')
            })
            .unwrap_or(after.len());
        while end > 0
            && after[..end]
                .chars()
                .next_back()
                .is_some_and(|ch| matches!(ch, '.' | ',' | ';' | ':' | '!' | '?'))
        {
            end -= 1;
        }
        let url = &after[..end];
        out.push_str(&osc8_link(url, url));
        rest = &after[end..];
    }
    out.push_str(rest);
    out
}

/// The OSC 9;4 progress sequence (`state=3` indeterminate while active,
/// `state=0` clears the indicator when idle).
#[must_use]
pub const fn progress_sequence(active: bool) -> &'static str {
    if active {
        "\x1b]9;4;3;0\x07"
    } else {
        "\x1b]9;4;0\x07"
    }
}

/// The OSC 9;4 determinate progress sequence (`state=1`, 0..=100 percent).
#[must_use]
pub fn progress_percent_sequence(percent: u8) -> String {
    format!("\x1b]9;4;1;{}\x07", percent.min(100))
}

/// The OSC 133 sequence for entering the given idle/running phase.
#[must_use]
pub const fn osc133_transition(was_running: bool, running: bool) -> Option<&'static str> {
    match (was_running, running) {
        (false, true) => Some(OSC133_RUNNING),
        (true, false) => Some(OSC133_READY),
        _ => None,
    }
}

fn parse_hex_component(part: &str) -> Option<u8> {
    let trimmed = part.trim();
    if trimmed.is_empty() || trimmed.len() > 4 {
        return None;
    }
    let value = u32::from_str_radix(trimmed, 16).ok()?;
    let scaled = match trimmed.len() {
        1 => value * 17,
        2 => value,
        3 => value / 16,
        _ => value >> 8,
    };
    u8::try_from(scaled.min(255)).ok()
}

fn parse_rgb(part: &str) -> Option<(u8, u8, u8)> {
    let rest = part.trim();
    if let Some(hex) = rest.strip_prefix('#') {
        if hex.len() == 6 {
            let r = u8::from_str_radix(&hex[0..2], 16).ok()?;
            let g = u8::from_str_radix(&hex[2..4], 16).ok()?;
            let b = u8::from_str_radix(&hex[4..6], 16).ok()?;
            return Some((r, g, b));
        }
        return None;
    }
    let body = rest.strip_prefix("rgb:")?;
    let mut components = body.split('/');
    let r = parse_hex_component(components.next()?)?;
    let g = parse_hex_component(components.next()?)?;
    let b = parse_hex_component(components.next()?)?;
    Some((r, g, b))
}

/// Parses one or more OSC colour-query replies into [`TerminalColors`].
#[must_use]
pub fn parse_color_responses(bytes: &[u8]) -> TerminalColors {
    let text = String::from_utf8_lossy(bytes);
    let mut colors = TerminalColors::default();
    let mut rest = text.as_ref();
    while let Some(start) = rest.find("\x1b]") {
        rest = &rest[start + 2..];
        let end = rest
            .find('\x07')
            .into_iter()
            .chain(rest.find("\x1b\\"))
            .min()
            .unwrap_or(rest.len());
        let body = &rest[..end];
        rest = rest.get(end..).unwrap_or("");
        let mut parts = body.split(';');
        let Some(code) = parts.next() else {
            continue;
        };
        let Some(payload) = parts.next() else {
            continue;
        };
        match code {
            "10" => {
                if let Some(rgb) = parse_rgb(payload) {
                    colors.fg = Some(rgb);
                }
            }
            "11" => {
                if let Some(rgb) = parse_rgb(payload) {
                    colors.bg = Some(rgb);
                }
            }
            "4" => {
                if let Some(color) = parts.next()
                    && let (Ok(index), Some(rgb)) = (payload.trim().parse::<u8>(), parse_rgb(color))
                {
                    colors.palette.push((index, rgb));
                }
            }
            "2031" => {
                let lower = payload.trim().to_ascii_lowercase();
                if lower == "dark" || lower == "1" || lower == "true" {
                    colors.dark = Some(true);
                } else if lower == "light" || lower == "0" || lower == "false" {
                    colors.dark = Some(false);
                }
            }
            _ => {}
        }
    }
    colors
}

/// Picks the concrete theme from the queried background colour / colour
/// scheme hint; `None` keeps the existing auto fallback.
#[must_use]
pub fn theme_from_colors(colors: &TerminalColors) -> Option<crate::theme::Theme> {
    if let Some((r, g, b)) = colors.bg {
        // Rec. 601 luma, fixed-point; below half is a dark background.
        let luma = u32::from(r) * 299 + u32::from(g) * 587 + u32::from(b) * 114;
        return Some(if luma < 127_500 {
            crate::theme::Theme::Dark
        } else {
            crate::theme::Theme::Light
        });
    }
    colors.dark.map(|dark| {
        if dark {
            crate::theme::Theme::Dark
        } else {
            crate::theme::Theme::Light
        }
    })
}

/// Best-effort truecolor capability probe (DECRQSS).
///
/// Returns whether the terminal echoed a 24-bit background; a timeout or
/// malformed report keeps the caller on the 256-color palette instead of
/// emitting sequences the terminal will misparse.
#[must_use]
pub fn probe_truecolor_support(render: &mut std::fs::File) -> bool {
    if render
        .write_all(TRUE_COLOR_QUERY.as_bytes())
        .and_then(|()| render.flush())
        .is_err()
    {
        return false;
    }
    #[cfg(unix)]
    {
        let fd = std::io::stdin().as_raw_fd();
        // SAFETY: `fcntl` on stdin reads/modifies plain status flags with no
        // aliasing side effects.
        let original_flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        // SAFETY: setting O_NONBLOCK on stdin for the bounded probe window;
        // the fd stays open and crossterm tolerates either mode.
        let nonblock_armed = original_flags >= 0
            && unsafe { libc::fcntl(fd, libc::F_SETFL, original_flags | libc::O_NONBLOCK) } >= 0;
        if !nonblock_armed {
            return false;
        }
        let mut bytes = Vec::with_capacity(128);
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(120);
        loop {
            if std::time::Instant::now() >= deadline {
                break;
            }
            let mut chunk = [0u8; 128];
            // SAFETY: `fd` is stdin and valid for the process lifetime; the
            // buffer is local and `read` touches no other state.
            let n = unsafe { libc::read(fd, chunk.as_mut_ptr().cast(), chunk.len()) };
            if n < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::WouldBlock {
                    let _outcome =
                        fr_timeout::WaitToken::new().wait_for(std::time::Duration::from_millis(5));
                    continue;
                }
                break;
            }
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..usize::try_from(n).unwrap_or(0)]);
            if decrqss_reply_supports_rgb(&bytes) {
                break;
            }
        }
        // SAFETY: restoring the original blocking mode on the still-open
        // stdin fd.
        unsafe { libc::fcntl(fd, libc::F_SETFL, original_flags) };
        decrqss_reply_supports_rgb(&bytes)
    }
    #[cfg(not(unix))]
    {
        false
    }
}

/// Best-effort startup colour probe.
///
/// Writes [`COLOR_QUERY`] to the render handle and reads stdin
/// (non-blocking) for a short window. Returns default empty colours when
/// stdin/stdout are not terminals or the terminal ignores the query.
#[must_use]
pub fn probe_terminal_colors(render: &mut std::fs::File) -> TerminalColors {
    if render
        .write_all(COLOR_QUERY.as_bytes())
        .and_then(|()| render.flush())
        .is_err()
    {
        return TerminalColors::default();
    }
    #[cfg(unix)]
    {
        let fd = std::io::stdin().as_raw_fd();
        // SAFETY: `fcntl` on stdin reads/modifies plain status flags with no
        // aliasing side effects.
        let original_flags = unsafe { libc::fcntl(fd, libc::F_GETFL) };
        // SAFETY: setting O_NONBLOCK on stdin for the bounded probe window;
        // the fd stays open and crossterm tolerates either mode.
        let nonblock_armed = original_flags >= 0
            && unsafe { libc::fcntl(fd, libc::F_SETFL, original_flags | libc::O_NONBLOCK) } >= 0;
        if !nonblock_armed {
            return TerminalColors::default();
        }
        let mut bytes = Vec::with_capacity(256);
        let deadline = std::time::Instant::now() + std::time::Duration::from_millis(120);
        loop {
            if std::time::Instant::now() >= deadline {
                break;
            }
            let mut chunk = [0u8; 128];
            // SAFETY: `fd` is stdin and valid for the process lifetime; the
            // buffer is local and `read` touches no other state.
            let n = unsafe { libc::read(fd, chunk.as_mut_ptr().cast(), chunk.len()) };
            if n < 0 {
                let error = std::io::Error::last_os_error();
                if error.kind() == std::io::ErrorKind::WouldBlock {
                    let _outcome =
                        fr_timeout::WaitToken::new().wait_for(std::time::Duration::from_millis(5));
                    continue;
                }
                break;
            }
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..usize::try_from(n).unwrap_or(0)]);
            let parsed = parse_color_responses(&bytes);
            if parsed.bg.is_some() && parsed.fg.is_some() {
                break;
            }
        }
        // SAFETY: restoring the original blocking mode on the still-open
        // stdin fd.
        unsafe { libc::fcntl(fd, libc::F_SETFL, original_flags) };
        parse_color_responses(&bytes)
    }
    #[cfg(not(unix))]
    {
        TerminalColors::default()
    }
}

#[cfg(test)]
mod tests {
    use super::{
        COLOR_QUERY, OSC133_READY, TerminalColors, decrqss_reply_supports_rgb, osc8_link,
        osc8_linkify, osc133_transition, parse_color_responses, progress_percent_sequence,
        progress_sequence, theme_from_colors,
    };

    #[test]
    fn decrqss_reports_distinguish_rgb_from_legacy_terminals() {
        assert!(decrqss_reply_supports_rgb(b"\x1bP1$r0;48:2::1:2:3\x1b\\"));
        assert!(decrqss_reply_supports_rgb(b"\x1bP1$r0;48;2;1;2;3\x1b\\"));
        assert!(!decrqss_reply_supports_rgb(b"\x1bP0$r0;48:5:236\x1b\\"));
        assert!(!decrqss_reply_supports_rgb(b"garbage"));
    }

    #[test]
    fn osc8_helpers_wrap_links_and_live_markers_are_stable() {
        assert_eq!(
            osc8_link("https://example.com", "docs"),
            "\x1b]8;;https://example.com\x1b\\docs\x1b]8;;\x1b\\"
        );
        let linked = osc8_linkify("see https://example.com/a. and http://x.test/b");
        assert!(
            linked.contains(
                "\x1b]8;;https://example.com/a\x1b\\https://example.com/a\x1b]8;;\x1b\\."
            ),
            "{linked}"
        );
        assert!(
            linked.contains("\x1b]8;;http://x.test/b\x1b\\http://x.test/b\x1b]8;;\x1b\\"),
            "{linked}"
        );
        let hostile = osc8_link("https://x/\x07\x1b]52;c;AAAA\x07", "label\x1b");
        assert!(
            !hostile.contains('\x07') && !hostile.contains("\x1b]52"),
            "control bytes must not break the OSC 8 frame: {hostile:?}"
        );
        let linked = osc8_linkify("https://x.test/a\x07\x1b]52;c;AAAA\x07tail");
        assert!(
            !linked.contains('\x07') && !linked.contains("\x1b]52"),
            "linkify must not emit raw control bytes: {linked:?}"
        );
        assert_eq!(osc133_transition(false, true), Some("\x1b]133;C\x07"));
        assert_eq!(osc133_transition(true, false), Some(OSC133_READY));
        assert_eq!(osc133_transition(false, false), None);
        assert_eq!(progress_sequence(true), "\x1b]9;4;3;0\x07");
        assert_eq!(progress_sequence(false), "\x1b]9;4;0\x07");
        assert_eq!(progress_percent_sequence(150), "\x1b]9;4;1;100\x07");
    }

    #[test]
    fn terminal_color_query_parses_osc_10_11_4_2031() {
        let bytes = b"\x1b]10;rgb:aaaa/bbbb/cccc\x07\x1b]11;#101112\x07\x1b]4;2;rgb:00/ff/00\x07\x1b]2031;dark\x07";
        let parsed = parse_color_responses(bytes);
        assert_eq!(parsed.fg, Some((0xaa, 0xbb, 0xcc)));
        assert_eq!(parsed.bg, Some((0x10, 0x11, 0x12)));
        assert_eq!(parsed.palette, vec![(2, (0, 255, 0))]);
        assert_eq!(parsed.dark, Some(true));
        assert_eq!(theme_from_colors(&parsed), Some(crate::theme::Theme::Dark));
        let light = TerminalColors {
            bg: Some((240, 240, 240)),
            ..TerminalColors::default()
        };
        assert_eq!(theme_from_colors(&light), Some(crate::theme::Theme::Light));
        assert_eq!(
            theme_from_colors(&TerminalColors {
                dark: Some(false),
                ..TerminalColors::default()
            }),
            Some(crate::theme::Theme::Light)
        );
        assert!(COLOR_QUERY.contains("\x1b]10;?\x07"));
        assert!(COLOR_QUERY.contains("\x1b]11;?\x07"));
        assert!(COLOR_QUERY.contains("\x1b]4;15;?\x07"));
        assert!(COLOR_QUERY.contains("\x1b]2031;?\x07"));
    }

    #[test]
    fn tmux_extended_keys_warning_triggers_only_in_tmux_without_enhancement() {
        let warning = crate::env::tmux_extended_keys_warning(true, false).expect("warning");
        assert!(warning.contains("extended-keys on"), "{warning}");
        assert!(crate::env::tmux_extended_keys_warning(true, true).is_none());
        assert!(crate::env::tmux_extended_keys_warning(false, false).is_none());
    }
}
