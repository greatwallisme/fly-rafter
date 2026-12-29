// Rust guideline compliant 2026-12-29
//! The dsh 0.4.0-rc.1 filesystem-tool guidance and `apply_patch` texts
//! (source-verbatim).
//!
//! The generated `catalog_gen.rs` stays pinned to the 0.2.1 extraction
//! surface until the PRD anchor moves in Phase 12; these constants carry
//! the 0.4.0 texts (`read`/`write`/`edit` guidance no longer mention the
//! observation policy, and `apply_patch` is new).

/// The `read` tool guidance (dsh `packages/fs/tool-fs/src/read.ts`).
pub const READ_GUIDANCE: &str = "Use the read tool — not shell commands like cat, sed, head, or tail — to inspect text files. \
     Use offset and limit to read a line range or continue a large file.";

/// The `write` tool guidance head (the dsh template before the optional
/// edit tail and period).
pub const WRITE_GUIDANCE_BASE: &str = "Read an existing file before overwriting it with write";

/// The `write` guidance tail while `edit` registers.
pub const WRITE_GUIDANCE_EDIT_TAIL: &str = " and prefer edit for targeted changes";

/// The closing period of the `write` guidance.
pub const WRITE_GUIDANCE_END: &str = ".";

/// The `edit` tool guidance (dsh `packages/fs/tool-fs/src/edit.ts`).
pub const EDIT_GUIDANCE: &str =
    "Read a file before editing it unless you just created or edited it in this session.";

/// The `apply_patch` tool description (dsh
/// `packages/fs/tool-fs/src/apply-patch.ts`).
pub const APPLY_PATCH_DESCRIPTION: &str = "Create, update, delete, or move UTF-8 text files with one patch; \
     prefer it over multiple edit calls when a change spans several files or separated regions.";

/// The `apply_patch` `input` parameter description (dsh
/// `packages/fs/tool-fs/src/apply-patch.ts`).
pub const APPLY_PATCH_INPUT_TEXT: &str = "Patch text: start with *** Begin Patch and end with *** End Patch. \
     Use *** Add File: path with + lines; *** Update File: path, optionally followed by *** Move to: path, \
     with @@ or @@ context and space-prefixed context, + added, or - removed lines; \
     *** End of File anchors the last hunk to the file end. Use *** Delete File: path to delete. \
     Paths are relative to the Session working directory.";

/// The `apply_patch` tool guidance (dsh
/// `packages/fs/tool-fs/src/apply-patch.ts`).
pub const APPLY_PATCH_GUIDANCE: &str = "Prefer apply_patch over separate edit calls for changes across files or separated regions. \
     Give every hunk enough surrounding context lines to match one place in the current file. \
     The whole patch is checked first (syntax, hunk matching, missing files) and a rejected patch changes nothing; \
     once applying starts, operations run in order, stop at the first failure, and are not rolled back, \
     so re-read affected files before retrying when needed.";

/// The shared skipped-answer guidance sentence (dsh
/// `skippedAnswerGuidance`, in both `ask_user_question` descriptions).
pub const SKIPPED_ANSWER_GUIDANCE: &str = "An answer item with empty selected and no custom means the user skipped that question: \
     continue without it, do not ask it again, and do not treat the skip as permission.";

/// The legacy `ask_user_question` tool description (dsh
/// `packages/interaction/tool-ask-user/src/index.ts`).
pub const ASK_USER_QUESTION_LEGACY_DESCRIPTION: &str = "Ask the user a concise question when you need confirmation, a choice, or missing information \
     before proceeding. An answer item with empty selected and no custom means the user skipped \
     that question: continue without it, do not ask it again, and do not treat the skip as \
     permission.";

/// The timed `ask_user_question` tool description (dsh
/// `packages/interaction/tool-ask-user/src/timed.ts`).
pub const ASK_USER_QUESTION_TIMED_DESCRIPTION: &str = "Ask brief, direct, self-contained questions about missing information, preferences, or \
     decisions. Use user-facing terms; assume no knowledge of background work or internal names. \
     Use distinct stable question IDs. An answer item with empty selected and no custom means the \
     user skipped that question: continue without it, do not ask it again, and do not treat the \
     skip as permission. A pending result instead means no answer batch arrived before the \
     timeout and the user can still answer.";

/// The `present` tool description (dsh 0.4
/// `packages/deliverables/tool-present/src/index.ts`).
pub const PRESENT_DESCRIPTION: &str = "Declare existing files as final deliverables for the user. \
     Hosts may show presented files only after your turn ends, so call it once the files are final. \
     If the user needs to review files earlier, such as before a tool call that waits for their answer, \
     link them in your message instead. Use it when the user needs a separate file, especially Office \
     documents, spreadsheets, and slide decks; prefer your final response when that suffices. \
     The user opens the current files; their contents are not copied.";

/// Composes the `write` guidance the way the dsh template does.
#[must_use]
pub fn write_guidance(with_edit: bool) -> String {
    let mut text = String::from(WRITE_GUIDANCE_BASE);
    if with_edit {
        text.push_str(WRITE_GUIDANCE_EDIT_TAIL);
    }
    text.push_str(WRITE_GUIDANCE_END);
    text
}

#[cfg(test)]
mod tests;
