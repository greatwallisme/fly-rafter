// Rust guideline compliant 2026-12-31
//! The model-visible goal-round prompt (dsh `goal-round-driver/src/prompt.ts`
//! 1:1).

use serde_json::{Value, json};

/// Renders the complete `<goal_round>` instruction retained in session
/// history.
///
/// The objective is JSON-quoted so multiline or tag-like text stays one
/// unambiguous data value (dsh `JSON.stringify(goal.objective)`); the rest
/// of the prompt is dsh source-verbatim.
#[must_use]
pub fn render_goal_round_prompt(objective: &str, round: i64, max_goal_rounds: i64) -> Value {
    let quoted = serde_json::to_string(objective).unwrap_or_else(|_| "\"\"".to_owned());
    let text = format!(
        "<goal_round>\nObjective: {quoted}\nRound: {round}/{max_goal_rounds}\n\nContinue working toward the objective in this same session. Treat the current workspace, tool results, and durable session state as authoritative; inspect them instead of assuming earlier narration is still current. Make concrete progress and verify the result. Before claiming completion, gather evidence that the whole objective is achieved, read the current goal, and mark it complete. If work remains, leave the goal active for the next round. Follow the configured goal-tool policy before reporting a blocker.\n</goal_round>"
    );
    json!([{ "type": "text", "text": text }])
}
