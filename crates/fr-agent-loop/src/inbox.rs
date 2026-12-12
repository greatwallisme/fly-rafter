pub use fr_wire::inbox::{
    InboxFoldError, InboxOutcome, InboxSplice, InboxSpliceError, InboxState, InboxTarget,
    PROJECTION_KEY, STATE_VERSION, fold_inbox, message_id, normalize_splice, plan_splice,
};
