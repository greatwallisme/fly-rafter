//! `fr headless --help` text for the dsh 0.4.0-rc.1 anchor; do not edit.
//!
//! @generated from the deepseek-harness 0.4.0-rc.1 `docs/cli-help.md`
//! headless block with the same brand mapping as `help_text.rs`
//! (`dsh --profile headless` -> `fr headless`, residual `dsh` -> `fr`).
//! The fixed extraction anchor is still 0.2.1-rc.2, so the 0.4 text lives
//! beside the generated 0.2.1 constant until Phase 12 moves the anchor,
//! regenerates `help_text.rs`, and deletes this module.

// Rust guideline compliant 2026-11-04

/// The `fr headless --help` output (dsh 0.4.0-rc.1), newline-terminated
/// per line.
pub const HEADLESS_HELP_V4: &str = concat!(
    "Usage: fr headless [options] [task...]\n",
    "\n",
    "Answer one task and exit; the answer goes to stdout and diagnostics to stderr.\n",
    "\n",
    "Arguments:\n",
    "  task                        the task text; multiple words are joined by\n",
    "                              spaces, and `-` reads stdin\n",
    "\n",
    "Options:\n",
    "  --json                      write newline-delimited run events to stdout\n",
    "                              instead of the final message\n",
    "  --session-id <id>           adopt the persisted Session with this id; an\n",
    "                              unknown id is an error\n",
    "  --permission-mode <preset>  select a configured permission preset for this\n",
    "                              task, including on resume\n",
    "  --approval-policy <policy>  set approval behavior after selecting the\n",
    "                              permission preset (choices: \"ask\", \"never\")\n",
    "  --add-dir <path>            allow an additional physical absolute directory\n",
    "                              under workspace-write (repeatable)\n",
    "  -h, --help                  show this help\n",
    "\n",
    "Examples:\n",
    "  fr headless \"run the tests\"          answer one task and exit\n",
    "  echo \"run the tests\" | fr headless   read the task from stdin\n",
    "  fr headless --json \"run the tests\"   emit machine-readable run events\n",
    "  fr headless --session-id session-… \"continue\"   resume an existing Session\n",
    "  fr headless --permission-mode workspace-write --add-dir /repo/.git \"commit the fix\"\n",
    "                                                        grant shared Git metadata for this task\n",
);
