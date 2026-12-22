use super::HostLink;
use crate::model::Level;
use crate::model::Model;
use crate::picker::Picker;
use crate::picker::PickerKind;
use crate::picker::PickerRow;
use serde_json::Value;
use serde_json::json;
use std::collections::VecDeque;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::sync::mpsc;

/// Opens the retained-terminal picker or runs one terminal command.
pub(super) fn run_terminal(
    link: &HostLink,
    model: &mut Model,
    args: &[String],
) -> Result<(), String> {
    match args {
        [] => open_terminal_picker(link, model),
        [verb] if verb == "list" => open_terminal_picker(link, model),
        [verb] if verb == "new" => {
            model.open_picker(terminal_shell_picker(link)?);
            Ok(())
        }
        [verb, shell] if verb == "new" => create_terminal(link, model, Some(shell)),
        [verb, id] if verb == "close" => close_terminal(link, model, id),
        [verb, id, title @ ..] if verb == "rename" && !title.is_empty() => {
            rename_terminal(link, model, id, &title.join(" "))
        }
        [id] => attach_terminal(link, model, id),
        _ => Err(
            "/terminal takes [list|new [<shell>]|close <id>|rename <id> <title>|<id>].".to_owned(),
        ),
    }
}

/// Opens the retained-terminal picker (`/terminal` and `/terminal list`).
pub(super) fn open_terminal_picker(link: &HostLink, model: &mut Model) -> Result<(), String> {
    let picker = terminal_picker(link, model)?;
    if picker.rows.is_empty() {
        model.notice(
            "No terminals are retained for this session; use /terminal new.".to_owned(),
            Level::Info,
        );
    } else {
        model.open_picker(picker);
    }
    Ok(())
}

/// Builds the retained-terminal picker.
pub(super) fn terminal_picker(link: &HostLink, model: &Model) -> Result<Picker, String> {
    use fr_wire::services::terminals_browser;
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_LIST,
        &json!({ "sessionId": model.session_id })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal list decode failed: {error}"))?;
    let rows = crate::terminal_view::parse_rows(&value)
        .into_iter()
        .map(|row| PickerRow::new(row.id.clone(), row.title.clone(), row.detail()))
        .collect();
    Ok(Picker::new(PickerKind::Terminal, "Terminals", rows))
}

/// Builds the shell picker for `/terminal new`.
pub(super) fn terminal_shell_picker(link: &HostLink) -> Result<Picker, String> {
    use fr_wire::services::terminals_browser;
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_SHELLS,
        b"{}",
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal shell list decode failed: {error}"))?;
    let rows = value
        .get("shells")
        .and_then(Value::as_array)
        .map(|shells| {
            shells
                .iter()
                .filter_map(|shell| {
                    let path = shell.get("path")?.as_str()?.to_owned();
                    let name = shell
                        .get("name")
                        .and_then(Value::as_str)
                        .unwrap_or(&path)
                        .to_owned();
                    Some(PickerRow::new(path.clone(), name, path))
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Picker::new(PickerKind::Shell, "Shells", rows))
}

/// The terminal overlay's body dimensions (border excluded).
pub(super) fn terminal_overlay_size() -> Option<(u16, u16)> {
    crossterm::terminal::size()
        .ok()
        .map(|(cols, rows)| (cols.saturating_sub(2).max(2), rows.saturating_sub(2).max(1)))
}

/// Creates one terminal and attaches it.
pub(super) fn create_terminal(
    link: &HostLink,
    model: &mut Model,
    shell: Option<&str>,
) -> Result<(), String> {
    use fr_wire::services::terminals_browser;
    let id = format!("term-{}", uuid::Uuid::new_v4().simple());
    let (cols, rows) = terminal_overlay_size().unwrap_or((80, 24));
    let mut request = json!({
        "sessionId": model.session_id,
        "cwd": model.cwd,
        "request": { "id": id, "cols": cols, "rows": rows }
    });
    if let Some(shell) = shell {
        request["request"]["shellPath"] = json!(shell);
    }
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_CREATE,
        &request.to_string().into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal create decode failed: {error}"))?;
    browser_error(&value)?;
    attach_terminal(link, model, &id)
}

/// Opens the attach stream for one terminal.
pub(super) fn attach_terminal(link: &HostLink, model: &mut Model, id: &str) -> Result<(), String> {
    use fr_wire::services::terminals_browser;
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_ATTACH_OPEN,
        &json!({ "sessionId": model.session_id, "id": id, "projection": "ansi" })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal attach decode failed: {error}"))?;
    browser_error(&value)?;
    let mut view = crate::terminal_view::TerminalView::from_open(id, &value)?;
    view.set_scrollback_limit(model.terminal_scrollback);
    model.terminal = Some(view);
    Ok(())
}

/// Closes one terminal.
pub(super) fn close_terminal(link: &HostLink, model: &mut Model, id: &str) -> Result<(), String> {
    use fr_wire::services::terminals_browser;
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_CLOSE,
        &json!({ "sessionId": model.session_id, "id": id })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal close decode failed: {error}"))?;
    browser_error(&value)?;
    if model.terminal.as_ref().is_some_and(|view| view.id == id) {
        model.terminal = None;
    }
    model.notice(format!("Terminal {id} closed."), Level::Info);
    Ok(())
}

/// Renames one terminal.
pub(super) fn rename_terminal(
    link: &HostLink,
    model: &mut Model,
    id: &str,
    title: &str,
) -> Result<(), String> {
    use fr_wire::services::terminals_browser;
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_RENAME,
        &json!({ "sessionId": model.session_id, "id": id, "title": title })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal rename decode failed: {error}"))?;
    browser_error(&value)?;
    model.notice(format!("Terminal {id} renamed."), Level::Info);
    Ok(())
}

/// Sends one input command through the attach poll's deposit arm.
pub(super) fn send_terminal_deposit(
    link: &HostLink,
    view: &crate::terminal_view::TerminalView,
    command: &Value,
) -> Result<(), String> {
    use fr_wire::services::terminals_browser;
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_ATTACH_POLL,
        &json!({ "streamId": view.stream_id, "deposit": command })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal deposit decode failed: {error}"))?;
    browser_error(&value)
}

/// Suspends the TUI terminal modes for an external editor. The alternate
/// screen is toggled only when the TUI itself owns one; main-screen mode
/// keeps the terminal scrollback the operator was looking at.
pub(super) fn suspend_terminal_for_editor<W: std::io::Write>(
    out: &mut W,
    alternate_screen: bool,
) -> std::io::Result<()> {
    use crossterm::event::{DisableBracketedPaste, DisableMouseCapture};
    use crossterm::terminal::LeaveAlternateScreen;
    if alternate_screen {
        crossterm::execute!(
            out,
            LeaveAlternateScreen,
            DisableBracketedPaste,
            DisableMouseCapture
        )
    } else {
        crossterm::execute!(out, DisableBracketedPaste)
    }
}

/// Restores the terminal modes after the external editor exits, mirroring
/// [`suspend_terminal_for_editor`].
pub(super) fn resume_terminal_after_editor<W: std::io::Write>(
    out: &mut W,
    alternate_screen: bool,
) -> std::io::Result<()> {
    use crossterm::event::{EnableBracketedPaste, EnableMouseCapture};
    use crossterm::terminal::EnterAlternateScreen;
    if alternate_screen {
        crossterm::execute!(
            out,
            EnterAlternateScreen,
            EnableBracketedPaste,
            EnableMouseCapture
        )
    } else {
        crossterm::execute!(out, EnableBracketedPaste)
    }
}

/// Runs `$VISUAL`/`$EDITOR` on the draft text, temporarily suspending the
/// terminal modes and restoring the same modes when the editor exits.
pub(super) fn run_external_editor<W: std::io::Write>(
    out: &mut W,
    initial: &str,
    alternate_screen: bool,
) -> Result<String, String> {
    use crossterm::terminal::{disable_raw_mode, enable_raw_mode};
    let editor = fr_config::process::var("VISUAL")
        .or_else(|_| fr_config::process::var("EDITOR"))
        .unwrap_or_else(|_| "vi".to_owned());
    if editor.trim().is_empty() {
        return Err("$VISUAL/$EDITOR is empty".to_owned());
    }
    let path = std::env::temp_dir().join(format!("fr-tui-draft-{}.md", uuid::Uuid::new_v4()));
    std::fs::write(&path, initial).map_err(|error| format!("draft write failed: {error}"))?;
    let _ = disable_raw_mode();
    let _ = suspend_terminal_for_editor(out, alternate_screen);
    let status = std::process::Command::new("sh")
        .arg("-c")
        .arg(format!("{editor} \"$1\""))
        .arg("sh")
        .arg(&path)
        .status();
    let _ = resume_terminal_after_editor(out, alternate_screen);
    let _ = enable_raw_mode();
    let result = match status {
        Ok(status) if status.success() => {
            fr_fs_util::read_to_string_bounded(&path, fr_fs_util::TOOL_READ_LIMIT, "tui file read")
                .map_err(|error| format!("external editor read failed: {error}"))
        }
        Ok(status) => Err(format!("external editor exited with {status}")),
        Err(error) => Err(format!("external editor failed to start: {error}")),
    };
    let _ = std::fs::remove_file(&path);
    result
}

/// Sends input bytes to the attached terminal and surfaces a deposit error.
pub(super) fn dispatch_terminal_send(link: &HostLink, model: &mut Model, data: &str) {
    let error = model.terminal.as_mut().and_then(|view| {
        if view.closed || !view.writable {
            return None;
        }
        let command = view.input_command(data);
        send_terminal_deposit(link, view, &command).err()
    });
    if let Some(message) = error {
        model.notice(message, Level::Error);
    }
}

/// Propagates terminal-size changes to an attached PTY as a `resize`
/// deposit command (the terminal view keeps the last sent dimensions).
pub(super) fn sync_terminal_resize(link: &HostLink, model: &mut Model) {
    let Some((cols, rows)) = terminal_overlay_size() else {
        return;
    };
    let error = model.terminal.as_mut().and_then(|view| {
        view.resize_command(cols, rows)
            .and_then(|command| send_terminal_deposit(link, view, &command).err())
    });
    if let Some(message) = error {
        model.notice(message, Level::Error);
    }
}

/// Opens one HTTP(S) hyperlink clicked in the terminal overlay.
///
/// The URL comes from untrusted child output: control bytes are refused,
/// only http/https schemes are accepted, and the process is spawned without
/// a shell so no argument can be reinterpreted. On Linux a graphical display
/// must be advertised (the same fail-closed rule as fr-settings).
pub(super) fn open_url(url: &str) -> Result<(), String> {
    validate_open_url(url)?;
    #[cfg(target_os = "macos")]
    let mut command = {
        let mut command = std::process::Command::new("open");
        command.arg(url);
        command
    };
    #[cfg(windows)]
    let mut command = {
        let mut command = std::process::Command::new("rundll32");
        command.arg("url.dll,FileProtocolHandler").arg(url);
        command
    };
    #[cfg(all(unix, not(target_os = "macos")))]
    let mut command = {
        let has_desktop = ["DISPLAY", "WAYLAND_DISPLAY"]
            .iter()
            .any(|name| fr_config::process::var(name).is_ok_and(|value| !value.trim().is_empty()));
        if !has_desktop {
            return Err("Cannot open link: no graphical display is available.".to_owned());
        }
        let mut command = std::process::Command::new("xdg-open");
        command.arg(url);
        command
    };
    let mut child = command
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .spawn()
        .map_err(|error| format!("Cannot open link: {error}"))?;
    // Opener wrappers exit quickly on failure (no handler, rejected URL).
    // Wait briefly to surface that status instead of claiming success; a
    // long-lived opener is handed to the bounded single reaper thread.
    let deadline = std::time::Instant::now() + std::time::Duration::from_millis(250);
    loop {
        match child.try_wait() {
            Ok(Some(status)) => {
                return if status.success() {
                    Ok(())
                } else {
                    Err(format!(
                        "Cannot open link: browser opener exited with {status}"
                    ))
                };
            }
            Ok(None) if std::time::Instant::now() >= deadline => break,
            Ok(None) => {
                let _outcome =
                    fr_timeout::WaitToken::new().wait_for(std::time::Duration::from_millis(10));
            }
            Err(error) => return Err(format!("Cannot open link: {error}")),
        }
    }
    reap_open_url_child(child);
    Ok(())
}

/// Validates one clicked hyperlink target before any opener is spawned.
pub(super) fn validate_open_url(url: &str) -> Result<(), String> {
    if url.is_empty() || url.chars().any(|ch| ch.is_control() || ch.is_whitespace()) {
        return Err("Refusing to open a malformed link.".to_owned());
    }
    let Some((scheme, _)) = url.split_once("://") else {
        return Err("Only http(s) links can be opened from the terminal overlay.".to_owned());
    };
    if scheme.eq_ignore_ascii_case("http") || scheme.eq_ignore_ascii_case("https") {
        Ok(())
    } else {
        Err("Only http(s) links can be opened from the terminal overlay.".to_owned())
    }
}

pub(super) const OPEN_URL_FAILURE_CAP: usize = 8;
static OPEN_URL_FAILURES: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

pub(super) fn record_open_url_failure(message: String) {
    if let Ok(mut failures) = OPEN_URL_FAILURES.lock() {
        if failures.len() >= OPEN_URL_FAILURE_CAP {
            failures.pop_front();
        }
        failures.push_back(message);
    }
}

/// Drains detached opener failures for the UI loop to surface as notices.
pub(super) fn take_open_url_failures() -> Vec<String> {
    OPEN_URL_FAILURES
        .lock()
        .map(|mut failures| failures.drain(..).collect())
        .unwrap_or_default()
}

type OpenUrlReaper = Mutex<mpsc::Sender<std::process::Child>>;
static OPEN_URL_REAPER: OnceLock<OpenUrlReaper> = OnceLock::new();

/// Hands a long-lived opener child to the single reaper thread.
fn reap_open_url_child(child: std::process::Child) {
    let Ok(sender) = OPEN_URL_REAPER
        .get_or_init(|| {
            let (tx, rx) = mpsc::channel::<std::process::Child>();
            let _ = std::thread::Builder::new()
                .name("fr-tui:open-url-reaper".to_owned())
                .spawn(move || {
                    for mut child in rx {
                        match child.wait() {
                            Ok(status) if !status.success() => {
                                record_open_url_failure(format!(
                                    "Link opener exited with {status}"
                                ));
                            }
                            Err(error) => {
                                record_open_url_failure(format!(
                                    "Link opener wait failed: {error}"
                                ));
                            }
                            Ok(_) => {}
                        }
                    }
                });
            Mutex::new(tx)
        })
        .lock()
    else {
        let mut child = child;
        let _ = child.wait();
        return;
    };
    if let Err(mpsc::SendError(mut child)) = sender.send(child) {
        let _ = child.wait();
    }
}

/// Polls the open attach stream and folds its frames.
///
/// Returns whether the view changed (so an idle terminal does not repaint).
pub(super) fn poll_terminal(link: &HostLink, model: &mut Model) -> Result<bool, String> {
    use fr_wire::services::terminals_browser;
    let Some(view) = model.terminal.as_mut() else {
        return Ok(false);
    };
    if view.closed {
        return Ok(false);
    }
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_ATTACH_POLL,
        &json!({ "streamId": view.stream_id, "cursor": view.cursor })
            .to_string()
            .into_bytes(),
    )?;
    let value: Value = serde_json::from_slice(&reply)
        .map_err(|error| format!("terminal poll decode failed: {error}"))?;
    view.apply_poll(&value)
}

/// Extracts a value-shaped browser refusal (`{error:{message}}`).
pub(super) fn browser_error(value: &Value) -> Result<(), String> {
    if let Some(error) = value.get("error") {
        let message = error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("terminal request refused");
        if let Some(cause) = error.pointer("/details/cause").and_then(Value::as_str) {
            return Err(format!("{message}: {cause}"));
        }
        return Err(message.to_owned());
    }
    Ok(())
}

/// Fetches the retained terminal count for one session.
pub(super) fn fetch_terminal_count(link: &HostLink, session: &str) -> Result<usize, String> {
    use fr_wire::services::terminals_browser;
    let bytes =
        serde_json::to_vec(&json!({ "sessionId": session })).map_err(|error| error.to_string())?;
    let reply = link.require(
        terminals_browser::SERVICE_NAME,
        terminals_browser::METHOD_LIST,
        &bytes,
    )?;
    let value: Value =
        serde_json::from_slice(&reply).map_err(|error| format!("terminal list decode: {error}"))?;
    if let Some(error) = value.get("error") {
        return Err(error
            .get("message")
            .and_then(Value::as_str)
            .unwrap_or("terminal list failed")
            .to_owned());
    }
    Ok(crate::terminal_view::parse_rows(&value).len())
}

/// Creates the terminal and wipes any prior screen content.
///
/// `Terminal::new` starts from an empty diff buffer, so without a clear the
/// first frame only writes its non-blank cells and any earlier screen bytes
/// (a previous main-screen session, or a multiplexer that preserved the
/// alternate buffer) show through every blank cell. Clearing through the
/// `Terminal` erases the screen and resets the diff base, so the first frame
/// paints from a clean canvas.
pub(super) fn open_terminal<B: ratatui::backend::Backend>(
    backend: B,
) -> std::io::Result<ratatui::Terminal<B>> {
    let mut terminal = ratatui::Terminal::new(backend)?;
    terminal.clear()?;
    Ok(terminal)
}

/// Suspends the process on SIGTSTP after restoring the terminal, then
/// re-enters the TUI modes when the process resumes.
pub(super) fn suspend_terminal<W: std::io::Write>(out: &mut W, alternate_screen: bool) {
    use crossterm::event::{
        DisableBracketedPaste, DisableMouseCapture, EnableBracketedPaste, EnableMouseCapture,
    };
    use crossterm::terminal::{
        EnterAlternateScreen, LeaveAlternateScreen, disable_raw_mode, enable_raw_mode,
    };
    let _ = disable_raw_mode();
    if alternate_screen {
        let _ = crossterm::execute!(
            out,
            LeaveAlternateScreen,
            DisableBracketedPaste,
            DisableMouseCapture
        );
    } else {
        let _ = crossterm::execute!(out, DisableBracketedPaste);
    }
    // SAFETY: SIGTSTP is a POSIX constant; raising it suspends this process
    // and returns only after SIGCONT.
    unsafe {
        libc::raise(libc::SIGTSTP);
    }
    if alternate_screen {
        let _ = crossterm::execute!(
            out,
            EnterAlternateScreen,
            EnableBracketedPaste,
            EnableMouseCapture
        );
    } else {
        let _ = crossterm::execute!(out, EnableBracketedPaste);
    }
    let _ = enable_raw_mode();
}
