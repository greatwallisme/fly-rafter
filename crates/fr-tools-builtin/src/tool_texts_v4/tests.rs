use super::*;

#[test]
fn write_guidance_composes_both_arms() {
    assert_eq!(
        write_guidance(true),
        "Read an existing file before overwriting it with write and prefer edit for targeted changes."
    );
    assert_eq!(
        write_guidance(false),
        "Read an existing file before overwriting it with write."
    );
}

#[test]
fn ask_descriptions_are_verbatim_with_the_skip_guidance() {
    assert_eq!(
        SKIPPED_ANSWER_GUIDANCE,
        "An answer item with empty selected and no custom means the user skipped that question: continue without it, do not ask it again, and do not treat the skip as permission."
    );
    assert_eq!(
        ASK_USER_QUESTION_LEGACY_DESCRIPTION,
        format!(
            "Ask the user a concise question when you need confirmation, a choice, or missing information before proceeding. {SKIPPED_ANSWER_GUIDANCE}"
        )
    );
    assert_eq!(
        ASK_USER_QUESTION_TIMED_DESCRIPTION,
        format!(
            "Ask brief, direct, self-contained questions about missing information, preferences, or decisions. Use user-facing terms; assume no knowledge of background work or internal names. Use distinct stable question IDs. {SKIPPED_ANSWER_GUIDANCE} A pending result instead means no answer batch arrived before the timeout and the user can still answer."
        )
    );
}
