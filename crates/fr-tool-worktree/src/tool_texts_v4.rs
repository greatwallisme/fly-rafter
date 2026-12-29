// Rust guideline compliant 2026-12-29
//! The dsh 0.4.0-rc.1 `enter_worktree` / `exit_worktree` texts
//! (source-verbatim).
//!
//! The generated `catalog_gen.rs` stays pinned to the 0.2.1 extraction
//! surface (`create_worktree`) until the PRD anchor moves in Phase 12;
//! these constants carry the 0.4.0 tool texts.

/// The `enter_worktree` tool description (dsh
/// `packages/experimental/tool-worktree/src/index.ts`).
pub const ENTER_WORKTREE_DESCRIPTION: &str = "Change this session's working directory to a Git worktree of the checkout it is in. \
     An existing worktree named name is entered as it is. Otherwise a new branch and worktree \
     are created from a local commit, branch, or tag, and uncommitted files stay in the source \
     checkout. exit_worktree returns to the source checkout.";

/// The `enter_worktree` `name` parameter description (dsh
/// `packages/experimental/tool-worktree/src/index.ts`).
pub const ENTER_WORKTREE_NAME_TEXT: &str = "Worktree to enter, also the branch name and checkout directory of a new one: \
     a few lowercase words joined by hyphens that describe the task, such as fix-login-retry. \
     Omit to create a worktree with a generated name.";

/// The `enter_worktree` `from` parameter description (dsh
/// `packages/experimental/tool-worktree/src/index.ts`).
pub const ENTER_WORKTREE_FROM_TEXT: &str = "Local commit, branch, or tag a new worktree starts from. Defaults to HEAD; \
     no fetch is performed. Fails when the worktree already exists.";

/// The `exit_worktree` tool description (dsh
/// `packages/experimental/tool-worktree/src/index.ts`).
pub const EXIT_WORKTREE_DESCRIPTION: &str = "Change this session's working directory from the worktree it is in back to the checkout \
     it entered that worktree from, and report the worktree left. The worktree and its branch remain.";
