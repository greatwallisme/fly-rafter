/// The `'ide'` service face: loopback selection sensing for editors.
pub mod ide {

    use serde::{Deserialize, Serialize};

    /// The provided service name consumers inject.
    pub const SERVICE_NAME: &str = "ide";

    /// Face metadata echo.
    pub const METHOD_DESCRIBE: u32 = 0;

    /// `{sessionId}` → `{pill, summary}` — the current owned selection's
    /// input-bar pill and one-line timeline digest (`null` when none).
    pub const METHOD_STATE: u32 = 1;

    /// `{sessionId}` → `{text}` — the rendered `<ide-context>` block for one
    /// submission (empty when no owned selection exists).
    pub const METHOD_CONTEXT: u32 = 2;

    /// `{sessionId}` → `{dismissed}` — discard the current selection pill and
    /// keep it out of the injection path until the editor reports a new one.
    pub const METHOD_DISMISS: u32 = 3;

    /// `{sessionId}` → `{consumed}` — one submission carried the current
    /// selection, so retire it from the following prompts.
    pub const METHOD_CONSUME: u32 = 4;

    /// Emit notification: the cached selection changed (or a connection ended).
    pub const EVENT_CHANGED: &str = "ide/selection-changed";

    /// The HTTP header the client sends on the WebSocket handshake to
    /// authenticate against the IDE extension.
    pub const AUTH_HEADER: &str = "x-fr-ide-authorization";

    /// The notification method the extension pushes.
    pub const NOTIFICATION_SELECTION_CHANGED: &str = "selection_changed";

    /// One selection snapshot as reported by the editor extension.
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    #[serde(rename_all = "camelCase")]
    pub struct IdeSelection {
        /// The selected text (empty when `selection.isEmpty`).
        pub text: String,
        /// Absolute path of the file.
        pub file_path: String,
        /// `file://` URL of the file.
        #[serde(default)]
        pub file_url: String,
        /// The selection range.
        pub selection: IdeSelectionRange,
    }

    /// A selection range in the editor (0-based positions).
    #[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
    pub struct IdeSelectionRange {
        /// Range start.
        pub start: IdePosition,
        /// Range end.
        pub end: IdePosition,
        /// True when there is no selection (cursor only / file switch).
        #[serde(rename = "isEmpty")]
        pub is_empty: bool,
    }

    /// A position in the editor (0-based line, 0-based UTF-16 character).
    #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
    pub struct IdePosition {
        /// 0-based line number.
        pub line: u32,
        /// 0-based character offset.
        pub character: u32,
    }

    impl IdeSelection {
        /// True when there is an active selection (not just a file open).
        #[must_use]
        pub const fn has_selection(&self) -> bool {
            !self.selection.is_empty
        }

        /// True when this snapshot says "no editor is open at all".
        #[must_use]
        pub const fn is_no_editor(&self) -> bool {
            self.file_path.is_empty() && !self.has_selection()
        }

        /// The 1-based start line for display.
        #[must_use]
        pub const fn start_line_display(&self) -> u32 {
            self.selection.start.line.saturating_add(1)
        }

        /// The 1-based end line for display.
        #[must_use]
        pub const fn end_line_display(&self) -> u32 {
            self.selection.end.line.saturating_add(1)
        }

        /// How many lines this selection covers as a 1-based closed range.
        #[must_use]
        pub const fn selection_line_count(&self) -> u32 {
            self.selection
                .end
                .line
                .saturating_sub(self.selection.start.line)
                .saturating_add(1)
        }
    }
}
