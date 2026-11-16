// Rust guideline compliant 2026-11-12
//! The local `/details` command: parsed and applied in the TUI input
//! path, never through the commands service.
//!
//! The parsing mirrors the dsh `runDetails` body at the pinned tui
//! commit (`index.ts:1161-1190`) for the adjudicated reasoning arm (PRD
//! 18.2 reasoning display); the tool-card visibility arm and the bare
//! selector degrade per PRD 19.2 item 52.

use crate::model::{Level, Model};

/// The dsh usage line, verbatim (`index.ts:1182`).
const USAGE: &str = "Usage: /details [collapsed|expanded|hidden] [reasoning [on|off]]";

/// What the local pass decided about one `/`-command line.
#[derive(Debug)]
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

/// The loop-owned action one local command requests.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LocalEffect {
    /// Start a fresh session and reset the view (`/clear`).
    Clear,
    /// Write the session's canonical JSONL log and report the path
    /// (`/export`).
    Export,
    /// Exit the process with this code (`/exit`).
    Exit(u32),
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
    let outcome = run_local(model, line);
    let disposition = match &outcome {
        DetailsOutcome::Applied | DetailsOutcome::Effect(_) => CommandDisposition::Consumed,
        DetailsOutcome::Failed(_) => CommandDisposition::Rejected,
        DetailsOutcome::NotLocal => CommandDisposition::Forward,
    };
    match disposition {
        CommandDisposition::Consumed => {
            model.input.clear();
            model.caret = 0;
            model.invalidate_completion();
            model.history.push(line.to_owned());
        }
        CommandDisposition::Rejected => {}
        CommandDisposition::Forward => forward(line),
    }
    let effect = match outcome {
        DetailsOutcome::Effect(effect) => Some(effect),
        _ => None,
    };
    (disposition, effect)
}

/// Applies one local command line to the model.
///
/// `/details` is applied in place. `/clear` and `/exit` are pure UI commands
/// whose work belongs to the loop (a fresh session, a process exit), so they
/// return [`DetailsOutcome::Effect`] and the loop carries it out. Anything
/// else is [`DetailsOutcome::NotLocal`] and reaches the commands service.
pub fn run_local(model: &mut Model, line: &str) -> DetailsOutcome {
    let mut tokens = line.split_whitespace();
    let Some(word) = tokens.next() else {
        return DetailsOutcome::NotLocal;
    };
    match word {
        "/clear" | "/export" | "/exit" => {
            // These take no arguments, so the argument check must not consume
            // a token the `/details` arm still has to read.
            if let Some(token) = tokens.next() {
                let command = word.trim_start_matches('/');
                let text = format!("/{command} takes no arguments; got \"{token}\".");
                model.notice(text.clone(), Level::Error);
                return DetailsOutcome::Failed(text);
            }
            return match word {
                "/clear" => DetailsOutcome::Effect(LocalEffect::Clear),
                "/export" => DetailsOutcome::Effect(LocalEffect::Export),
                _ => DetailsOutcome::Effect(LocalEffect::Exit(0)),
            };
        }
        "/details" => {}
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
}
