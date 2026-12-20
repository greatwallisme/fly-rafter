// Rust guideline compliant 2026-11-12
//! The local `/details` command: parsed and applied in the TUI input
//! path, never through the commands service.
//!
//! The parsing mirrors the dsh `runDetails` body at the pinned tui
//! commit (`index.ts:1161-1190`) for the adjudicated reasoning arm (PRD
//! 18.2 reasoning display); the tool-card visibility arm and the bare
//! selector degrade per PRD 19.2 item 52.

use crate::model::{Level, Model};

use fr_wire::services::agent_presets;

use std::sync::Arc;

/// The dsh usage line, verbatim (`index.ts:1182`).
const USAGE: &str = "Usage: /details [collapsed|expanded|hidden] [reasoning [on|off]]";

/// Renders one local usage error and returns the failed outcome (the
/// draft stays in the editor for correction).
fn local_usage(model: &mut Model, text: &str) -> DetailsOutcome {
    model.notice(text.to_owned(), Level::Error);
    DetailsOutcome::Failed(text.to_owned())
}

/// What the local pass decided about one `/`-command line.
#[derive(Debug, PartialEq, Eq)]
pub enum DetailsOutcome {
    /// The reasoning gate was switched (or the bare state notice fired);
    /// the input line is consumed.
    Applied,
    /// The command was local but its arguments are not supported: the
    /// payload is the dsh verbatim unknown-argument error; the input line
    /// stays for editing.
    Failed(String),
    /// A local command that the UI loop must carry out itself (`/clear`
    /// starts a fresh session, `/exit` ends the process): the line is
    /// consumed here and the loop reacts to the returned effect.
    Effect(LocalEffect),
    /// Not a local command: fall through to the commands service.
    NotLocal,
}

/// One `/model` selection request (the pre-validated route half).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ModelChoice {
    /// The provider route key.
    pub provider: String,
    /// The model id inside that route.
    pub model: String,
    /// The optional reasoning-effort id (validated by the agent service).
    pub reasoning_effort: Option<String>,
}

/// The loop-owned action one local command requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalEffect {
    /// Start a fresh session and reset the view (`/clear` / `/new`).
    Clear,
    /// Write the session's canonical JSONL log and report the path
    /// (`/export`).
    Export,
    /// Exit the process with this code (`/exit`).
    Exit(u32),
    /// Select an Agent preset for the current one (`/preset <id>`). The
    /// resolution (roster read, registry write) belongs to the loop, so
    /// the pure module carries only the requested id.
    Preset(String),
    /// List the provider/model catalog, or select one route
    /// (`/model [<provider>/<model> [effort]]`).
    Model(Option<ModelChoice>),
    /// Render the session diagnostics notice (`/status`).
    Status,
    /// List persisted sessions, or adopt one (`/resume [<id>]`).
    Resume(Option<String>),
    /// Show the current title, or rename the session (`/rename [<title>]`).
    Rename(Option<String>),
    /// Fork this session, optionally at a durable sequence (`/fork [<seq>]`).
    Fork(Option<u64>),
    /// Inspect or mutate reminders (`/schedule ...`).
    Schedule(Vec<String>),
    /// Inspect or mutate the pending-prompt queue (`/queue ...`).
    Queue(Vec<String>),
    /// Attach one file by adding its `@` mention to the draft (`/attach`).
    Attach(String),
    /// Pin or unpin the current session (`/pin` / `/unpin`).
    Pin(bool),
    /// Archive or unarchive the current session (`/archive` / `/unarchive`).
    Archive(bool),
    /// Open the latest submitted plan document (`/plan show`).
    PlanShow,
    /// Inspect, preview, or kill one background job (`/jobs ...`).
    Jobs(Vec<String>),
    /// Open the workflow run list overlay (`/workflows`).
    Workflows,
    /// List a directory or preview a text file (`/files ...`).
    Files(Vec<String>),
    /// List the current profile's plugin rows (`/plugins`).
    Plugins,
    /// List the active MCP servers (`/mcp`).
    Mcp,
    /// Inspect a settings namespace (`/config [<ns>]`).
    Config(Vec<String>),
    /// Inspect or write a credential reference (`/key ...`).
    Key(Vec<String>),
    /// Inspect this session's latest workspace changes (`/changes ...`).
    Changes(Vec<String>),
    /// Inspect or control the current session's terminal (`/terminal ...`).
    Terminal(Vec<String>),
    /// Show the registry-derived keybinding table (`/hotkeys`).
    Hotkeys,
    /// Open the interactive TUI settings overlay (`/settings`).
    Settings,
    /// Select the terminal theme (`/theme [auto|dark|light]`).
    Theme(Option<String>),
    /// Select the TUI presentation mode (`/tui-mode [fullscreen|regular]`).
    TuiMode(Option<String>),
    /// Open the read-only session tree (`/tree`).
    Tree,
}

/// The input path's disposition for one command line (the PRD 19.2 item
/// 52 local-interception policy): only a `NotLocal` line reaches the
/// commands service.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CommandDisposition {
    /// A local command consumed the line: clear the input and record it.
    Consumed,
    /// A local command rejected its arguments; `run_local` already
    /// rendered the notice and the input line stays for editing.
    Rejected,
    /// Not a local command: forward to the commands service.
    Forward,
}

/// Classifies one command line through the local pass. The three-way
/// match keeps `Failed` out of the commands-service branch.
pub fn command_disposition(model: &mut Model, line: &str) -> CommandDisposition {
    match run_local(model, line) {
        DetailsOutcome::Applied | DetailsOutcome::Effect(_) => CommandDisposition::Consumed,
        DetailsOutcome::Failed(_) => CommandDisposition::Rejected,
        DetailsOutcome::NotLocal => CommandDisposition::Forward,
    }
}

/// Settles one command line: the local pass runs first and `forward`
/// (the commands-service bridge) runs only for a `NotLocal` line.
///
/// Returns the disposition plus the effect the loop must carry out (the
/// `/clear` and `/exit` arms need the session/service faces this pure module
/// does not hold).
pub fn settle_command_line<F>(
    model: &mut Model,
    line: &str,
    forward: F,
) -> (CommandDisposition, Option<LocalEffect>)
where
    F: FnOnce(&str),
{
    settle_command_line_with_presets(model, line, forward, None)
}

/// [`settle_command_line`] with the Agent-preset roster lister injected
/// (the loop passes the host-backed one so a bare `/preset` lists the
/// real roster; the pure tests pass a scripted one or `None`).
pub fn settle_command_line_with_presets<F>(
    model: &mut Model,
    line: &str,
    forward: F,
    presets: Option<&PresetLister>,
) -> (CommandDisposition, Option<LocalEffect>)
where
    F: FnOnce(&str),
{
    let outcome = run_local_with_presets(model, line, presets);
    let disposition = match &outcome {
        DetailsOutcome::Applied | DetailsOutcome::Effect(_) => CommandDisposition::Consumed,
        DetailsOutcome::Failed(_) => CommandDisposition::Rejected,
        DetailsOutcome::NotLocal => CommandDisposition::Forward,
    };
    match disposition {
        CommandDisposition::Consumed => {
            model.clear_input();
            model.push_history(line.to_owned());
        }
        CommandDisposition::Rejected => {}
        CommandDisposition::Forward => {
            // A forwarded command detaches from the editor the moment Enter
            // is pressed (the dsh submit semantics): the buffer is consumed
            // so no stale `/name` keeps a slash-completion query alive while
            // the command runs. History is recorded at the reply boundary
            // (a matched command) or by the prompt submit (an unknown
            // `/name`), and a failed execute restores the line.
            model.clear_input();
            forward(line);
        }
    }
    let effect = match outcome {
        DetailsOutcome::Effect(effect) => Some(effect),
        _ => None,
    };
    (disposition, effect)
}

/// The roster lister a bare `/preset` calls.
///
/// The loop injects the host-backed one; the pure tests pass a scripted
/// one or none. Keeping the settle signature link-free keeps the parsing
/// unit tests hermetic.
pub type PresetLister = Arc<dyn Fn() -> Result<Vec<(String, String)>, String> + Send + Sync>;

/// Opens the Agent-preset picker over the injected roster.
///
/// A bare `/preset` is a discovery command: the operator should not have
/// to type an id they have never seen. A refused or absent roster still
/// says so in a notice (never swallowed), and no empty picker is opened.
fn open_preset_picker(model: &mut Model, presets: Option<&PresetLister>) {
    let Some(list) = presets else {
        model.notice(
            format!(
                "the preset roster is unavailable: this build composes no {}.{} face",
                agent_presets::SERVICE_NAME,
                agent_presets::METHOD_ROSTER
            ),
            Level::Info,
        );
        return;
    };
    match list() {
        Ok(rows) if rows.is_empty() => {
            model.notice("No agent presets are registered.", Level::Info);
        }
        Ok(rows) => {
            let current = model.agent_preset.clone();
            let rows = rows
                .into_iter()
                .map(|(id, name)| {
                    let label = if name.trim().is_empty() || name == id {
                        id.clone()
                    } else {
                        name
                    };
                    let row = crate::picker::PickerRow::new(id.clone(), label, id.clone());
                    if current.as_deref() == Some(id.as_str()) {
                        row.current()
                    } else {
                        row
                    }
                })
                .collect();
            let mut picker = crate::picker::Picker::new(
                crate::picker::PickerKind::Preset,
                "Agent presets",
                rows,
            );
            if let Some(current) = current {
                let _ = picker.select_value(&current);
            }
            model.open_picker(picker);
        }
        Err(error) => {
            model.notice(
                format!("the preset roster is unavailable: {error}"),
                Level::Info,
            );
        }
    }
}

/// Applies one local command line to the model.
///
/// `/details` is applied in place; the session, model, schedule and queue
/// commands are loop-owned effects. Anything else is
/// [`DetailsOutcome::NotLocal`] and reaches the commands service.
pub fn run_local(model: &mut Model, line: &str) -> DetailsOutcome {
    run_local_with_presets(model, line, None)
}

/// The link-free rung behind [`run_local`].
///
/// `/preset` with no id opens the roster picker through the injected
/// [`PresetLister`]; every other arm is identical to [`run_local`].
#[expect(
    clippy::too_many_lines,
    reason = "the local-command dispatch mirrors the dsh enter decision table in one ordered pass"
)]
pub fn run_local_with_presets(
    model: &mut Model,
    line: &str,
    presets: Option<&PresetLister>,
) -> DetailsOutcome {
    let mut tokens = line.split_whitespace();
    let Some(word) = tokens.next() else {
        return DetailsOutcome::NotLocal;
    };
    match word {
        "/clear" | "/new" | "/export" | "/exit" | "/status" | "/pin" | "/unpin" | "/archive"
        | "/unarchive" | "/plugins" | "/mcp" | "/hotkeys" | "/settings" | "/tree"
        | "/workflows" => {
            // These take no arguments, so the argument check must not consume
            // a token the `/details` arm still has to read.
            if let Some(token) = tokens.next() {
                let command = word.trim_start_matches('/');
                let text = format!("/{command} takes no arguments; got \"{token}\".");
                model.notice(text.clone(), Level::Error);
                return DetailsOutcome::Failed(text);
            }
            return match word {
                "/clear" | "/new" => DetailsOutcome::Effect(LocalEffect::Clear),
                "/export" => DetailsOutcome::Effect(LocalEffect::Export),
                "/status" => DetailsOutcome::Effect(LocalEffect::Status),
                "/pin" => DetailsOutcome::Effect(LocalEffect::Pin(true)),
                "/unpin" => DetailsOutcome::Effect(LocalEffect::Pin(false)),
                "/archive" => DetailsOutcome::Effect(LocalEffect::Archive(true)),
                "/unarchive" => DetailsOutcome::Effect(LocalEffect::Archive(false)),
                "/plugins" => DetailsOutcome::Effect(LocalEffect::Plugins),
                "/mcp" => DetailsOutcome::Effect(LocalEffect::Mcp),
                "/hotkeys" => DetailsOutcome::Effect(LocalEffect::Hotkeys),
                "/settings" => DetailsOutcome::Effect(LocalEffect::Settings),
                "/tree" => DetailsOutcome::Effect(LocalEffect::Tree),
                "/workflows" => DetailsOutcome::Effect(LocalEffect::Workflows),
                _ => DetailsOutcome::Effect(LocalEffect::Exit(0)),
            };
        }
        "/model" => {
            let route = tokens.next().map(str::to_owned);
            let effort = tokens.next().map(str::to_owned);
            if tokens.next().is_some() {
                return local_usage(
                    model,
                    "/model takes at most a <provider>/<model> route and one reasoning effort.",
                );
            }
            let Some(route) = route else {
                return DetailsOutcome::Effect(LocalEffect::Model(None));
            };
            let Some((provider, model_id)) = route.split_once('/') else {
                return local_usage(model, "/model route must be spelled <provider>/<model>.");
            };
            if provider.is_empty() || model_id.is_empty() {
                return local_usage(model, "/model route must be spelled <provider>/<model>.");
            }
            return DetailsOutcome::Effect(LocalEffect::Model(Some(ModelChoice {
                provider: provider.to_owned(),
                model: model_id.to_owned(),
                reasoning_effort: effort,
            })));
        }
        "/resume" => {
            let id = tokens.next().map(str::to_owned);
            if tokens.next().is_some() {
                return local_usage(model, "/resume takes at most one session id.");
            }
            return DetailsOutcome::Effect(LocalEffect::Resume(id));
        }
        "/rename" => {
            // The title is the rest of the line, so spaces are preserved
            // (the command word is the first whitespace-separated token).
            let title = line
                .trim_start()
                .strip_prefix("/rename")
                .unwrap_or("")
                .trim();
            return DetailsOutcome::Effect(LocalEffect::Rename(
                (!title.is_empty()).then(|| title.to_owned()),
            ));
        }
        "/fork" => {
            let boundary = tokens.next().map(str::to_owned);
            if tokens.next().is_some() {
                return local_usage(model, "/fork takes at most one durable sequence number.");
            }
            let Some(boundary) = boundary else {
                return DetailsOutcome::Effect(LocalEffect::Fork(None));
            };
            let Ok(sequence) = boundary.parse::<u64>() else {
                return local_usage(model, "/fork sequence must be a non-negative integer.");
            };
            return DetailsOutcome::Effect(LocalEffect::Fork(Some(sequence)));
        }
        "/schedule" => {
            return DetailsOutcome::Effect(LocalEffect::Schedule(
                tokens.map(str::to_owned).collect(),
            ));
        }
        "/queue" => {
            return DetailsOutcome::Effect(LocalEffect::Queue(tokens.map(str::to_owned).collect()));
        }
        "/files" => {
            // The path is the rest of the line, so spaces survive (one
            // reserved `read` verb; every other spelling is a path).
            let args: Vec<String> = tokens.map(str::to_owned).collect();
            return DetailsOutcome::Effect(LocalEffect::Files(args));
        }
        "/jobs" => {
            let args: Vec<String> = tokens.map(str::to_owned).collect();
            if args.len() > 2 {
                return local_usage(model, "/jobs takes [kill|show] <id> only.");
            }
            return DetailsOutcome::Effect(LocalEffect::Jobs(args));
        }
        "/plan" => {
            // `/plan` itself is the commands-service planner; only the
            // read-only `show` subcommand is a TUI-local overlay.
            if tokens.next() != Some("show") {
                return DetailsOutcome::NotLocal;
            }
            if tokens.next().is_some() {
                return local_usage(model, "/plan show takes no arguments.");
            }
            return DetailsOutcome::Effect(LocalEffect::PlanShow);
        }
        "/attach" => {
            let path = line
                .trim_start()
                .strip_prefix("/attach")
                .unwrap_or("")
                .trim()
                .trim_matches('"')
                .trim_matches('\'')
                .to_owned();
            if path.is_empty() {
                // Bare `/attach` opens the file browser; the operator
                // should not have to type a path from memory.
                return DetailsOutcome::Effect(LocalEffect::Attach(String::new()));
            }
            return DetailsOutcome::Effect(LocalEffect::Attach(path));
        }
        "/config" => {
            return DetailsOutcome::Effect(LocalEffect::Config(
                tokens.map(str::to_owned).collect(),
            ));
        }
        "/key" => {
            return DetailsOutcome::Effect(LocalEffect::Key(tokens.map(str::to_owned).collect()));
        }
        "/changes" => {
            return DetailsOutcome::Effect(LocalEffect::Changes(
                tokens.map(str::to_owned).collect(),
            ));
        }
        "/terminal" => {
            return DetailsOutcome::Effect(LocalEffect::Terminal(
                tokens.map(str::to_owned).collect(),
            ));
        }
        "/tui-mode" => {
            let mode = tokens.next().map(str::to_owned);
            if tokens.next().is_some() {
                return local_usage(model, "/tui-mode takes at most fullscreen|regular.");
            }
            if let Some(mode) = &mode
                && !matches!(mode.as_str(), "fullscreen" | "regular")
            {
                return local_usage(model, "/tui-mode expects fullscreen or regular.");
            }
            return DetailsOutcome::Effect(LocalEffect::TuiMode(mode));
        }
        "/theme" => {
            let value = tokens.next().map(str::to_owned);
            if tokens.next().is_some() {
                return local_usage(model, "/theme takes at most one of auto|dark|light|system.");
            }
            if let Some(value) = &value
                && !matches!(value.as_str(), "auto" | "dark" | "light" | "system")
            {
                return local_usage(model, "/theme expects auto, dark, light, or system.");
            }
            return DetailsOutcome::Effect(LocalEffect::Theme(value));
        }
        "/details" => {}
        "/preset" => {
            // The Agent-preset selector: `/preset` alone opens the roster
            // picker, `/preset <id>` selects directly. Like `/clear`, the
            // write is the loop's, so an id becomes an effect; more than
            // one id is a usage error.
            let id = tokens.next().map(str::to_owned);
            if tokens.next().is_some() {
                let text = "/preset takes at most one preset id.".to_owned();
                model.notice(text.clone(), Level::Error);
                return DetailsOutcome::Failed(text);
            }
            let Some(id) = id else {
                open_preset_picker(model, presets);
                return DetailsOutcome::Applied;
            };
            return DetailsOutcome::Effect(LocalEffect::Preset(id));
        }
        _ => return DetailsOutcome::NotLocal,
    }
    let unknown = |model: &mut Model, token: &str| {
        let text = format!("Unknown /details argument \"{token}\". {USAGE}");
        model.notice(text.clone(), Level::Error);
        DetailsOutcome::Failed(text)
    };
    // The dsh loop shifts tokens and reads `tokens[0]` for the `reasoning`
    // value word; a peekable iterator gives the same look-ahead.
    let mut reasoning: Option<bool> = None;
    let mut tokens = tokens.peekable();
    while let Some(token) = tokens.next() {
        match token {
            // The visibility arm has no fr carrier (PRD 19.2 item 52);
            // it degrades to the same unknown-argument error.
            "collapsed" | "expanded" | "hidden" => return unknown(model, token),
            "reasoning" => match tokens.peek() {
                Some(&"on") => {
                    tokens.next();
                    reasoning = Some(true);
                }
                Some(&"off") => {
                    tokens.next();
                    reasoning = Some(false);
                }
                // The bare word toggles (the dsh `!showReasoning` arm).
                _ => reasoning = Some(!model.show_reasoning),
            },
            other => return unknown(model, other),
        }
    }
    let shown = match reasoning {
        Some(value) => {
            model.show_reasoning = value;
            value
        }
        // The bare command degrades to a state notice instead of the dsh
        // selector overlay (PRD 19.2 item 52).
        None => model.show_reasoning,
    };
    model.notice(
        if shown {
            "Reasoning blocks shown."
        } else {
            "Reasoning blocks hidden."
        }
        .to_owned(),
        Level::Info,
    );
    DetailsOutcome::Applied
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Block;

    fn model() -> Model {
        Model::new("s", "/tmp")
    }

    /// The latest notice text in the timeline (blocks carry notices).
    fn last_notice(model: &Model) -> &str {
        for block in model.blocks.iter().rev() {
            if let Block::Notice(notice) = block {
                return notice.text.as_str();
            }
        }
        panic!("no notice block");
    }

    #[test]
    fn details_reasoning_toggles_with_the_verbatim_notice() {
        let mut model = model();
        assert!(model.show_reasoning);
        assert!(matches!(
            run_local(&mut model, "/details reasoning off"),
            DetailsOutcome::Applied
        ));
        assert!(!model.show_reasoning);
        assert_eq!(last_notice(&model), "Reasoning blocks hidden.");
        assert!(matches!(
            run_local(&mut model, "/details reasoning on"),
            DetailsOutcome::Applied
        ));
        assert!(model.show_reasoning);
        assert_eq!(last_notice(&model), "Reasoning blocks shown.");
        // The bare word toggles (the dsh `!showReasoning` arm).
        assert!(matches!(
            run_local(&mut model, "/details   reasoning"),
            DetailsOutcome::Applied
        ));
        assert!(!model.show_reasoning);
        assert_eq!(last_notice(&model), "Reasoning blocks hidden.");
    }

    #[test]
    fn bare_details_reports_the_current_reasoning_state() {
        let mut model = model();
        assert!(matches!(
            run_local(&mut model, "/details"),
            DetailsOutcome::Applied
        ));
        let notice = last_notice(&model);
        assert_eq!(notice, "Reasoning blocks shown.");
    }

    #[test]
    fn details_unknown_arguments_report_the_dsh_usage() {
        let mut model = model();
        for line in [
            "/details bogus",
            "/details collapsed",
            "/details reasoning bogus",
        ] {
            let DetailsOutcome::Failed(text) = run_local(&mut model, line) else {
                panic!("{line} must fail locally");
            };
            let token = line.split_whitespace().next_back().unwrap_or("bogus");
            let expected = format!("Unknown /details argument \"{token}\". {USAGE}");
            assert_eq!(text, expected);
            // A failed line stays in the editor for correction.
            assert!(model.show_reasoning);
        }
    }

    #[test]
    fn failed_details_stay_local() {
        let mut model = model();
        let mut forwarded = 0;
        // The input carries the command line the operator typed.
        model.input = "/compact".to_owned();
        model.caret = model.input.len();
        let (disposition, effect) =
            settle_command_line(&mut model, "/details bogus", |_| forwarded += 1);
        assert_eq!(disposition, CommandDisposition::Rejected);
        assert_eq!(effect, None);
        assert_eq!(forwarded, 0);
        let (disposition, effect) =
            settle_command_line(&mut model, "/details reasoning off", |_| forwarded += 1);
        assert_eq!(disposition, CommandDisposition::Consumed);
        assert_eq!(effect, None);
        assert_eq!(forwarded, 0);
        let (disposition, effect) = settle_command_line(&mut model, "/compact", |_| forwarded += 1);
        assert_eq!(disposition, CommandDisposition::Forward);
        assert_eq!(effect, None);
        assert_eq!(forwarded, 1);
        // A forwarded command leaves the editor immediately: the line is a
        // detached command, not a draft, so no stale slash query survives.
        assert!(model.input.is_empty(), "forward clears the editor");
        assert_eq!(model.caret, 0);
    }

    #[test]
    fn clear_and_exit_are_local_effects() {
        let mut model = model();
        let mut forwarded = 0;
        let (disposition, effect) = settle_command_line(&mut model, "/clear", |_| forwarded += 1);
        assert_eq!(disposition, CommandDisposition::Consumed);
        assert_eq!(effect, Some(LocalEffect::Clear));
        let (disposition, effect) = settle_command_line(&mut model, "/export", |_| forwarded += 1);
        assert_eq!(disposition, CommandDisposition::Consumed);
        assert_eq!(effect, Some(LocalEffect::Export));
        let (disposition, effect) = settle_command_line(&mut model, "/exit", |_| forwarded += 1);
        assert_eq!(disposition, CommandDisposition::Consumed);
        assert_eq!(effect, Some(LocalEffect::Exit(0)));
        // Neither reached the commands service.
        assert_eq!(forwarded, 0);
    }

    #[test]
    fn clear_and_exit_reject_arguments_verbatim() {
        let mut model = model();
        for (line, command, token) in [
            ("/clear now", "clear", "now"),
            ("/export out.zip", "export", "out.zip"),
            ("/exit 1", "exit", "1"),
        ] {
            let DetailsOutcome::Failed(text) = run_local(&mut model, line) else {
                panic!("{line} must fail locally");
            };
            assert_eq!(
                text,
                format!("/{command} takes no arguments; got \"{token}\".")
            );
        }
    }

    #[test]
    fn other_commands_are_not_local() {
        let mut model = model();
        for line in [
            "/compact",
            "/plan",
            "/plan off",
            "/detailsx",
            "plain text",
            "/details-on",
            "/clearx",
            "/exiting",
            "/exports",
        ] {
            assert!(matches!(
                run_local(&mut model, line),
                DetailsOutcome::NotLocal
            ));
        }
    }

    /// `/preset <id>` becomes a loop effect carrying the id; the local
    /// pass never performs the registry write itself (the pure module has
    /// no host link).
    #[test]
    fn preset_with_an_id_requests_the_loop_select() {
        let mut model = model();
        let outcome = run_local(&mut model, "/preset minimal");
        assert_eq!(
            outcome,
            DetailsOutcome::Effect(LocalEffect::Preset("minimal".to_owned()))
        );
        // Two ids are a usage error and stay in the editor.
        let DetailsOutcome::Failed(text) = run_local(&mut model, "/preset a b") else {
            panic!("two ids must fail locally");
        };
        assert_eq!(text, "/preset takes at most one preset id.");
    }

    /// A bare `/preset` opens the roster picker over the injected lister,
    /// with the session's current preset selected; it never forwards to
    /// the commands service.
    #[test]
    fn bare_preset_opens_the_roster_picker_on_the_current_row() {
        let mut model = model();
        model.agent_preset = Some("ptc".to_owned());
        let lister: PresetLister = std::sync::Arc::new(|| {
            Ok(vec![
                ("standard".to_owned(), "Standard".to_owned()),
                ("ptc".to_owned(), "PTC".to_owned()),
            ])
        });
        let outcome = run_local_with_presets(&mut model, "/preset", Some(&lister));
        assert!(matches!(outcome, DetailsOutcome::Applied));
        let picker = model.picker.as_ref().expect("the roster picker opens");
        assert_eq!(picker.kind, crate::picker::PickerKind::Preset);
        assert_eq!(picker.rows.len(), 2);
        let selected = picker.selected_row().expect("the current row is selected");
        assert_eq!(selected.value, "ptc");
        assert!(selected.current, "the current preset is marked");
        assert_eq!(
            picker.confirm().map(|choice| choice.value),
            Some("ptc".to_owned())
        );
    }

    /// A bare `/preset` with a refused lister reports the failure in the
    /// notice rather than swallowing it, and one with no lister says the
    /// face is absent; neither opens an empty picker.
    #[test]
    fn bare_preset_reports_a_refused_or_absent_lister() {
        let mut model = model();
        let refused: PresetLister =
            std::sync::Arc::new(|| Err("agentPresets not composed".to_owned()));
        assert!(matches!(
            run_local_with_presets(&mut model, "/preset", Some(&refused)),
            DetailsOutcome::Applied
        ));
        assert!(last_notice(&model).contains("agentPresets not composed"));
        assert!(model.picker.is_none());
        assert!(matches!(
            run_local_with_presets(&mut model, "/preset", None),
            DetailsOutcome::Applied
        ));
        assert!(last_notice(&model).contains("roster is unavailable"));
        assert!(model.picker.is_none());
    }

    /// The model command: a bare call lists, a route selects, and a
    /// malformed route stays in the editor with a usage notice.
    #[test]
    fn model_lists_selects_and_rejects_malformed_routes() {
        let mut model = model();
        assert_eq!(
            run_local(&mut model, "/model"),
            DetailsOutcome::Effect(LocalEffect::Model(None))
        );
        let choice = ModelChoice {
            provider: "deepseek-official".to_owned(),
            model: "deepseek-flash".to_owned(),
            reasoning_effort: Some("high".to_owned()),
        };
        assert_eq!(
            run_local(&mut model, "/model deepseek-official/deepseek-flash high"),
            DetailsOutcome::Effect(LocalEffect::Model(Some(choice.clone())))
        );
        assert_eq!(
            run_local(&mut model, "/model deepseek-official/deepseek-flash"),
            DetailsOutcome::Effect(LocalEffect::Model(Some(ModelChoice {
                reasoning_effort: None,
                ..choice
            })))
        );
        for line in [
            "/model deepseek-flash",
            "/model /deepseek-flash",
            "/model deepseek-official/ high extra",
        ] {
            assert!(
                matches!(run_local(&mut model, line), DetailsOutcome::Failed(_)),
                "{line} must fail locally"
            );
        }
    }

    /// The session commands are all local effects, never commands-service
    /// forwards.
    #[test]
    fn session_commands_are_local_effects() {
        let mut model = model();
        for (line, expected) in [
            ("/status", LocalEffect::Status),
            ("/resume", LocalEffect::Resume(None)),
            (
                "/resume session-1",
                LocalEffect::Resume(Some("session-1".to_owned())),
            ),
            ("/new", LocalEffect::Clear),
            ("/rename", LocalEffect::Rename(None)),
            (
                "/rename a new title",
                LocalEffect::Rename(Some("a new title".to_owned())),
            ),
            ("/fork", LocalEffect::Fork(None)),
            ("/fork 42", LocalEffect::Fork(Some(42))),
            ("/pin", LocalEffect::Pin(true)),
            ("/unpin", LocalEffect::Pin(false)),
            ("/archive", LocalEffect::Archive(true)),
            ("/unarchive", LocalEffect::Archive(false)),
            ("/attach", LocalEffect::Attach(String::new())),
            (
                "/attach /tmp/a.png",
                LocalEffect::Attach("/tmp/a.png".to_owned()),
            ),
            ("/schedule", LocalEffect::Schedule(Vec::new())),
            (
                "/schedule delete schedule-1",
                LocalEffect::Schedule(vec!["delete".to_owned(), "schedule-1".to_owned()]),
            ),
            ("/plan show", LocalEffect::PlanShow),
            ("/files", LocalEffect::Files(Vec::new())),
            ("/jobs", LocalEffect::Jobs(Vec::new())),
            (
                "/jobs kill job-1",
                LocalEffect::Jobs(vec!["kill".to_owned(), "job-1".to_owned()]),
            ),
            (
                "/files read src/main.rs",
                LocalEffect::Files(vec!["read".to_owned(), "src/main.rs".to_owned()]),
            ),
            (
                "/files read src/my file.rs",
                LocalEffect::Files(vec![
                    "read".to_owned(),
                    "src/my".to_owned(),
                    "file.rs".to_owned(),
                ]),
            ),
            ("/queue", LocalEffect::Queue(Vec::new())),
            (
                "/queue drop 2",
                LocalEffect::Queue(vec!["drop".to_owned(), "2".to_owned()]),
            ),
            ("/plugins", LocalEffect::Plugins),
            ("/mcp", LocalEffect::Mcp),
            ("/config", LocalEffect::Config(Vec::new())),
            ("/key", LocalEffect::Key(Vec::new())),
            ("/changes", LocalEffect::Changes(Vec::new())),
            ("/terminal", LocalEffect::Terminal(Vec::new())),
            ("/workflows", LocalEffect::Workflows),
        ] {
            let mut forwarded = 0;
            let (disposition, effect) = settle_command_line(&mut model, line, |_| forwarded += 1);
            assert_eq!(disposition, CommandDisposition::Consumed, "{line}");
            assert_eq!(effect, Some(expected), "{line}");
            assert_eq!(forwarded, 0, "{line} must not forward");
        }
    }

    /// Usage errors for the new commands keep the draft and name the
    /// offending argument.
    #[test]
    fn new_command_usage_errors_stay_local() {
        let mut model = model();
        for line in [
            "/status now",
            "/new later",
            "/pin maybe",
            "/resume one two",
            "/fork -1",
            "/fork 1 2",
            "/plan show now",
        ] {
            let mut forwarded = 0;
            let (disposition, effect) = settle_command_line(&mut model, line, |_| forwarded += 1);
            assert_eq!(disposition, CommandDisposition::Rejected, "{line}");
            assert_eq!(effect, None, "{line}");
            assert_eq!(forwarded, 0, "{line} must not forward");
        }
    }

    /// `/preset` is a local command: it never reaches the commands
    /// service, and a bare call consumes the line.
    #[test]
    fn preset_stays_local_and_never_forwards() {
        let mut model = model();
        let mut forwarded = 0;
        let (disposition, effect) = settle_command_line(&mut model, "/preset ptc", |_| {
            forwarded += 1;
        });
        assert_eq!(disposition, CommandDisposition::Consumed);
        assert_eq!(effect, Some(LocalEffect::Preset("ptc".to_owned())));
        assert_eq!(forwarded, 0);
    }
    #[test]
    fn hotkeys_settings_theme_and_tui_mode_are_local_effects() {
        let mut model = model();
        assert_eq!(
            run_local(&mut model, "/hotkeys"),
            DetailsOutcome::Effect(LocalEffect::Hotkeys)
        );
        assert_eq!(
            run_local(&mut model, "/settings"),
            DetailsOutcome::Effect(LocalEffect::Settings)
        );
        assert_eq!(
            run_local(&mut model, "/theme dark"),
            DetailsOutcome::Effect(LocalEffect::Theme(Some("dark".to_owned())))
        );
        assert_eq!(
            run_local(&mut model, "/theme"),
            DetailsOutcome::Effect(LocalEffect::Theme(None))
        );
        assert!(matches!(
            run_local(&mut model, "/theme neon"),
            DetailsOutcome::Failed(_)
        ));
        assert_eq!(
            run_local(&mut model, "/tui-mode regular"),
            DetailsOutcome::Effect(LocalEffect::TuiMode(Some("regular".to_owned())))
        );
        assert_eq!(
            run_local(&mut model, "/tree"),
            DetailsOutcome::Effect(LocalEffect::Tree)
        );
        assert!(matches!(
            run_local(&mut model, "/tui-mode split"),
            DetailsOutcome::Failed(_)
        ));
    }
}
