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

/// The loop-owned action one local command requests.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LocalEffect {
    /// Start a fresh session and reset the view (`/clear`).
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

/// The roster lister a bare `/preset` calls.
///
/// The loop injects the host-backed one; the pure tests pass a scripted
/// one or none. Keeping the settle signature link-free keeps the parsing
/// unit tests hermetic.
pub type PresetLister = Arc<dyn Fn() -> Result<Vec<(String, String)>, String> + Send + Sync>;

/// The notice a bare `/preset` renders: the roster with the current row
/// marked, or the reason it could not be read. Never swallowed — an
/// absent face and a refused read both say so.
fn preset_roster_notice(model: &Model, presets: Option<&PresetLister>) -> String {
    let mut lines = vec!["Agent presets (the current session runs one):".to_owned()];
    match presets {
        Some(list) => match list() {
            Ok(rows) => {
                for (id, name) in rows {
                    let marker = if model.agent_preset.as_deref() == Some(id.as_str()) {
                        " *"
                    } else {
                        ""
                    };
                    lines.push(format!("  {id} — {name}{marker}"));
                }
                lines.push("Select one with /preset <id>.".to_owned());
            }
            Err(error) => lines.push(format!("the preset roster is unavailable: {error}")),
        },
        None => lines.push(format!(
            "the preset roster is unavailable: this build composes no {}.{} face",
            agent_presets::SERVICE_NAME,
            agent_presets::METHOD_ROSTER
        )),
    }
    lines.join("\n")
}

/// Applies one local command line to the model.
///
/// `/details` is applied in place; `/clear`, `/exit` and `/preset` are
/// loop-owned effects. Anything else is [`DetailsOutcome::NotLocal`] and
/// reaches the commands service.
pub fn run_local(model: &mut Model, line: &str) -> DetailsOutcome {
    run_local_with_presets(model, line, None)
}

/// The link-free rung behind [`run_local`].
///
/// `/preset` with no id lists the roster through the injected
/// [`PresetLister`]; every other arm is identical to [`run_local`].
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
        "/preset" => {
            // The Agent-preset selector: `/preset` alone lists the roster
            // (a notice), `/preset <id>` selects. Like `/clear`, the work
            // is the loop's, so an id becomes an effect; more than one id
            // is a usage error.
            let id = tokens.next().map(str::to_owned);
            if tokens.next().is_some() {
                let text = "/preset takes at most one preset id.".to_owned();
                model.notice(text.clone(), Level::Error);
                return DetailsOutcome::Failed(text);
            }
            let Some(id) = id else {
                model.notice(preset_roster_notice(model, presets), Level::Info);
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

    /// A bare `/preset` lists the roster the injected lister answers,
    /// marking the session's current preset; the list is a notice, not a
    /// forward to the commands service.
    #[test]
    fn bare_preset_lists_the_roster_and_marks_the_current() {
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
        let notice = last_notice(&model);
        assert!(notice.contains("standard — Standard"), "{notice}");
        assert!(
            notice.contains("ptc — PTC *"),
            "the current row is marked: {notice}"
        );
        assert!(notice.contains("/preset <id>"), "{notice}");
    }

    /// A bare `/preset` with a refused lister reports the failure in the
    /// notice rather than swallowing it, and one with no lister says the
    /// face is absent.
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
        assert!(matches!(
            run_local_with_presets(&mut model, "/preset", None),
            DetailsOutcome::Applied
        ));
        assert!(last_notice(&model).contains("roster is unavailable"));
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
}
