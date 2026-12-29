// Rust guideline compliant 2026-12-29
//! The timed `ask_user_question` parameter table (dsh
//! `packages/interaction/tool-ask-user/src/timed.ts`).

use serde_json::{Value, json};

use super::{ask_user_question_parameters, timed_timeout_parameter};

/// The timed variant's parameter table (dsh `registerTimedAskUser`):
/// the questions array plus the optional `timeout` wait parameter.
#[must_use]
pub fn timed_ask_user_question_parameters(default_seconds: i64) -> Value {
    let legacy = ask_user_question_parameters();
    let mut questions = legacy
        .pointer("/properties/questions")
        .cloned()
        .unwrap_or(Value::Null);
    if let Some(object) = questions.as_object_mut() {
        object.insert(
            "description".to_owned(),
            json!("Questions to ask the user."),
        );
    }
    json!({
        "type": "object",
        "properties": {
            "questions": questions,
            "timeout": timed_timeout_parameter(default_seconds),
        },
        "required": ["questions"],
    })
}
