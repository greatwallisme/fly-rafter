// Rust guideline compliant 2026-11-09
//! `/goal`: the goal status block, create/edit/pause/resume/clear, and
//! the objective-attachment followup (dsh `command-goal` verbatim).

use serde_json::{Value, json};

use crate::builtins::{OpError, call, send_user_message};
use crate::types::{CommandDefinition, CommandHost, CommandResult, Invocation};

/// The missing-goal status text.
pub const NO_GOAL: &str =
    "No goal is currently set.\nUsage: /goal [<objective>|clear|edit <objective>|pause|resume]";

/// The invalid-edit usage text.
pub const INVALID_EDIT: &str = "Goal editing requires a replacement objective.\nUsage: /goal [<objective>|clear|edit <objective>|pause|resume]";

/// The expected domain refusal's fixed guidance.
pub const GOAL_STATE_TEXT: &str =
    "The goal command is not valid for the current state. Run /goal to view available commands.";

/// The attachment rejection for non-create/edit branches.
pub const ATTACHMENT_REJECT: &str =
    "Attachments only accompany a goal objective: /goal <objective> or /goal edit <objective>.";

/// The objective-attachment followup text.
pub const ATTACHMENT_PROMPT: &str = "Reference attachments for the goal objective.";

/// The `/goal` command definition.
#[must_use]
pub fn definition() -> CommandDefinition {
    CommandDefinition {
        definition_id: Some("fr-command-goal".to_owned()),
        name: "goal".to_owned(),
        description: "Set or view the goal for a long-running task".to_owned(),
        hint: Some("[<objective>|clear|edit <objective>|pause|resume]".to_owned()),
        attachments: true,
        record_input: true,
        handler: std::sync::Arc::new(handler),
    }
}

/// The parsed sub-command.
#[derive(Debug, Clone, PartialEq, Eq)]
enum GoalKind {
    /// Show the current goal.
    Show,
    /// Clear the current goal.
    Clear,
    /// Pause the current goal.
    Pause,
    /// Resume the current goal.
    Resume,
    /// `edit` with no replacement objective.
    InvalidEdit,
    /// Replace the objective.
    Edit(String),
    /// Create a goal.
    Create(String),
}

/// Parses one raw input (the dsh `parseGoalCommand` grammar).
fn parse(input: &str) -> GoalKind {
    let text = input.trim();
    if text.is_empty() {
        return GoalKind::Show;
    }
    if text.eq_ignore_ascii_case("clear") {
        return GoalKind::Clear;
    }
    if text.eq_ignore_ascii_case("pause") {
        return GoalKind::Pause;
    }
    if text.eq_ignore_ascii_case("resume") {
        return GoalKind::Resume;
    }
    if text.eq_ignore_ascii_case("edit") {
        return GoalKind::InvalidEdit;
    }
    let prefix: String = text.chars().take(4).collect();
    if prefix.eq_ignore_ascii_case("edit") {
        let rest = &text[4..];
        if rest.starts_with(char::is_whitespace) {
            return GoalKind::Edit(rest.trim().to_owned());
        }
    }
    GoalKind::Create(text.to_owned())
}

/// The missing-state text for one verb.
fn missing(verb: &str) -> String {
    format!(
        "No goal is currently set; /goal {verb} requires one. Usage: /goal \
         [<objective>|clear|edit <objective>|pause|resume]"
    )
}

/// The phase of one view (the default is the durable `active`).
fn phase(view: &Value) -> &str {
    view.get("phase")
        .and_then(Value::as_str)
        .unwrap_or("active")
}

/// The immutable `{id, revision}` reference of one view.
fn reference(view: &Value) -> Result<(String, i64), String> {
    let id = view
        .get("id")
        .and_then(Value::as_str)
        .ok_or_else(|| "goal view carries no id".to_owned())?;
    let revision = view
        .get("revision")
        .and_then(Value::as_i64)
        .ok_or_else(|| "goal view carries no revision".to_owned())?;
    Ok((id.to_owned(), revision))
}

/// The command hint for one phase/activation pair (dsh verbatim).
fn command_hint(phase: &str, activation: &str) -> &'static str {
    match phase {
        "complete" => "/goal <objective>, /goal clear",
        "paused" | "blocked" => "/goal edit <objective>, /goal resume, /goal clear",
        _ if activation == "armed" => "/goal edit <objective>, /goal pause, /goal clear",
        _ => "/goal edit <objective>, /goal resume, /goal clear",
    }
}

/// Renders the status block (dsh `renderGoal`).
fn render_goal(title: &str, view: &Value) -> CommandResult {
    let phase = phase(view);
    let activation = view
        .get("activation")
        .and_then(Value::as_str)
        .unwrap_or("disarmed");
    let mut lines = vec![title.to_owned(), format!("Status: {phase}")];
    if phase == "blocked" {
        let code = view
            .pointer("/blockedReason/code")
            .and_then(Value::as_str)
            .unwrap_or("");
        let message = view
            .pointer("/blockedReason/message")
            .and_then(Value::as_str)
            .unwrap_or("");
        lines.push(format!("Blocker: {code}: {message}"));
    }
    lines.push(format!(
        "Objective: {}",
        view.get("objective").and_then(Value::as_str).unwrap_or("")
    ));
    lines.push(format!(
        "Rounds: {}/{}",
        view.get("roundsStarted")
            .and_then(Value::as_i64)
            .unwrap_or(0),
        view.get("maxGoalRounds")
            .and_then(Value::as_i64)
            .unwrap_or(0)
    ));
    lines.push(format!("Activation: {activation}"));
    lines.push(String::new());
    lines.push(format!("Commands: {}", command_hint(phase, activation)));
    CommandResult::success(lines.join("\n"))
}

/// One goal-service operation.
fn goal_op(host: &dyn CommandHost, method: u32, payload: &Value) -> Result<Value, OpError> {
    let reply = call(
        host,
        fr_wire::services::goals::SERVICE_NAME,
        method,
        payload,
    )
    .map_err(OpError::Transport)?;
    match crate::builtins::Reply::of(reply) {
        crate::builtins::Reply::Value(value) => Ok(value),
        crate::builtins::Reply::Domain(_) => Err(OpError::Domain),
    }
}

/// Reads the current goal view (the `null` arm stays `None`).
fn goal_get(host: &dyn CommandHost, agent: &str) -> Result<Option<Value>, OpError> {
    let value = goal_op(
        host,
        fr_wire::services::goals::METHOD_GET,
        &json!({ "agent": agent }),
    )?;
    Ok(value.get("goal").filter(|goal| !goal.is_null()).cloned())
}

/// Settles one mutation, submitting the objective attachments after a
/// successful create/edit.
fn settle_mutation(
    invocation: &Invocation<'_>,
    op: Result<Value, OpError>,
    title: &str,
) -> Result<CommandResult, String> {
    let value = match op {
        Ok(value) => value,
        Err(OpError::Domain) => return Ok(CommandResult::error(GOAL_STATE_TEXT)),
        Err(OpError::Transport(message)) => return Err(message),
    };
    let view = value.get("goal").cloned().unwrap_or(Value::Null);
    if !invocation.attachments.is_empty() {
        let mut content = invocation.attachments.to_vec();
        content.push(json!({ "type": "text", "text": ATTACHMENT_PROMPT }));
        send_user_message(
            invocation.host,
            invocation.agent,
            fr_wire::services::agent::METHOD_FOLLOWUP,
            &content,
            &json!({ "kind": "user" }),
        )?;
    }
    Ok(render_goal(title, &view))
}

/// The create branch; a completed current goal is replaceable.
fn create_branch(
    invocation: &Invocation<'_>,
    current: Option<&Value>,
    objective: &str,
) -> Result<CommandResult, String> {
    if let Some(view) = current
        && phase(view) != "complete"
    {
        return Ok(CommandResult::error(format!(
            "A goal is already {}. Use /goal edit <objective> to change it or \
             /goal clear before replacing it.",
            phase(view)
        )));
    }
    settle_mutation(
        invocation,
        goal_op(
            invocation.host,
            fr_wire::services::goals::METHOD_CREATE,
            &json!({ "agent": invocation.agent, "objective": objective }),
        ),
        "Goal created",
    )
}

/// The edit branch (a completed goal starts a new one).
fn edit_branch(
    invocation: &Invocation<'_>,
    current: Option<&Value>,
    objective: &str,
) -> Result<CommandResult, String> {
    let Some(view) = current else {
        return Ok(CommandResult::error(missing("edit")));
    };
    if phase(view) == "complete" {
        return create_branch(invocation, current, objective);
    }
    let (id, revision) = reference(view)?;
    settle_mutation(
        invocation,
        goal_op(
            invocation.host,
            fr_wire::services::goals::METHOD_EDIT,
            &json!({
                "agent": invocation.agent,
                "id": id,
                "revision": revision,
                "objective": objective,
            }),
        ),
        "Goal updated",
    )
}

/// The pause branch.
fn pause_branch(
    invocation: &Invocation<'_>,
    current: Option<&Value>,
) -> Result<CommandResult, String> {
    let Some(view) = current else {
        return Ok(CommandResult::error(missing("pause")));
    };
    let (id, revision) = reference(view)?;
    settle_mutation(
        invocation,
        goal_op(
            invocation.host,
            fr_wire::services::goals::METHOD_PAUSE,
            &json!({ "agent": invocation.agent, "id": id, "revision": revision }),
        ),
        "Goal paused",
    )
}

/// The resume branch.
fn resume_branch(
    invocation: &Invocation<'_>,
    current: Option<&Value>,
) -> Result<CommandResult, String> {
    let Some(view) = current else {
        return Ok(CommandResult::error(missing("resume")));
    };
    let (id, revision) = reference(view)?;
    settle_mutation(
        invocation,
        goal_op(
            invocation.host,
            fr_wire::services::goals::METHOD_RESUME,
            &json!({ "agent": invocation.agent, "id": id, "revision": revision }),
        ),
        "Goal resumed",
    )
}

/// The clear branch.
fn clear_branch(
    invocation: &Invocation<'_>,
    current: Option<&Value>,
) -> Result<CommandResult, String> {
    let Some(view) = current else {
        return Ok(CommandResult::success("No goal to clear."));
    };
    let (id, revision) = reference(view)?;
    match goal_op(
        invocation.host,
        fr_wire::services::goals::METHOD_CLEAR,
        &json!({ "agent": invocation.agent, "id": id, "revision": revision }),
    ) {
        Ok(_) => Ok(CommandResult::success("Goal cleared.")),
        Err(OpError::Domain) => Ok(CommandResult::error(GOAL_STATE_TEXT)),
        Err(OpError::Transport(message)) => Err(message),
    }
}

/// The `/goal` handler.
fn handler(invocation: &Invocation<'_>) -> Result<CommandResult, String> {
    let kind = parse(invocation.raw_input);
    if !invocation.attachments.is_empty()
        && !matches!(kind, GoalKind::Create(_) | GoalKind::Edit(_))
    {
        return Ok(CommandResult::error(ATTACHMENT_REJECT));
    }
    let current = match goal_get(invocation.host, invocation.agent) {
        Ok(current) => current,
        Err(OpError::Domain) => return Ok(CommandResult::error(GOAL_STATE_TEXT)),
        Err(OpError::Transport(message)) => return Err(message),
    };
    match kind {
        GoalKind::Show => Ok(current.map_or_else(
            || CommandResult::success(NO_GOAL),
            |view| render_goal("Goal", &view),
        )),
        GoalKind::InvalidEdit => Ok(CommandResult::error(INVALID_EDIT)),
        GoalKind::Create(objective) => create_branch(invocation, current.as_ref(), &objective),
        GoalKind::Edit(objective) => edit_branch(invocation, current.as_ref(), &objective),
        GoalKind::Pause => pause_branch(invocation, current.as_ref()),
        GoalKind::Resume => resume_branch(invocation, current.as_ref()),
        GoalKind::Clear => clear_branch(invocation, current.as_ref()),
    }
}

#[cfg(test)]
mod tests {
    use super::{GoalKind, command_hint, missing, parse};

    #[test]
    fn parses_the_control_words_case_insensitively() {
        assert_eq!(parse(""), GoalKind::Show);
        assert_eq!(parse("CLEAR"), GoalKind::Clear);
        assert_eq!(
            parse("pause everything"),
            GoalKind::Create("pause everything".to_owned())
        );
        assert_eq!(parse("edit"), GoalKind::InvalidEdit);
        assert_eq!(parse("EDIT\n second"), GoalKind::Edit("second".to_owned()));
        assert_eq!(
            parse("  new goal  "),
            GoalKind::Create("new goal".to_owned())
        );
    }

    #[test]
    fn hints_cover_the_four_states() {
        assert_eq!(
            command_hint("complete", "armed"),
            "/goal <objective>, /goal clear"
        );
        assert_eq!(
            command_hint("paused", "armed"),
            "/goal edit <objective>, /goal resume, /goal clear"
        );
        assert_eq!(
            command_hint("active", "armed"),
            "/goal edit <objective>, /goal pause, /goal clear"
        );
        assert_eq!(
            command_hint("active", "disarmed"),
            "/goal edit <objective>, /goal resume, /goal clear"
        );
        assert!(
            missing("pause").starts_with("No goal is currently set; /goal pause requires one.")
        );
    }
}
