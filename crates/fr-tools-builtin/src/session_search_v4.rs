//! The dsh 0.4.0-rc.1 `session_search` / `session_event_search` parameter
//! tables and descriptions (catalog-verbatim).
//!
//! The generated `catalog_gen.rs` stays pinned to the 0.2.1 extraction
//! surface until the PRD anchor moves in Phase 12; these constants carry the
//! 0.4.0 semantic-field shape (`fields` replaces `availability`,
//! `event_types`, `event_surfaces`, and `surfaces`) so the tools match the
//! 0.4.0 catalog now.

/// The `session_search` tool description (dsh 0.4.0 catalog-verbatim).
pub const SESSION_SEARCH_DESCRIPTION: &str = "Search titles, prompts, responses, thinking, and tool activity of prior sessions in the caller workspace and return one representative match per session.";

/// The `session_event_search` tool description (dsh 0.4.0
/// catalog-verbatim).
pub const SESSION_EVENT_SEARCH_DESCRIPTION: &str = "Search titles, prompts, responses, thinking, and tool activity in one authorized session; the current session excludes the step performing this call.";

/// The `session_search` parameter table (dsh 0.4.0 catalog-verbatim).
pub const SESSION_SEARCH_PARAMETERS_JSON: &str = r#"{
  "type": "object",
  "properties": {
    "query": {
      "type": "string",
      "description": "Full-text query over prior session history. Every word must appear in the text, ignoring case; quote words to match them as one phrase."
    },
    "session_ids": {
      "type": "array",
      "description": "Optional session ids to include.",
      "items": {
        "type": "string"
      }
    },
    "created_at_from": {
      "type": "string",
      "description": "Inclusive timezone-qualified ISO 8601 creation-time lower bound."
    },
    "created_at_to": {
      "type": "string",
      "description": "Inclusive timezone-qualified ISO 8601 creation-time upper bound."
    },
    "parent_session_ids": {
      "type": "array",
      "description": "Optional direct parent session ids.",
      "items": {
        "type": "string"
      }
    },
    "include_root_sessions": {
      "type": "boolean",
      "description": "Include sessions with no parent in the parent filter."
    },
    "fields": {
      "type": "array",
      "description": "Fields to search: session titles, user prompts, assistant responses, assistant thinking, tool calls, or tool results. Omit for the default fields. A field this deployment does not index is skipped; asking only for unindexed fields is an error that lists the indexed ones.",
      "items": {
        "type": "string",
        "enum": [
          "title",
          "prompt",
          "response",
          "thinking",
          "tool-call",
          "tool-result"
        ]
      }
    },
    "event_seq_from": {
      "type": "integer",
      "description": "Inclusive event sequence lower bound."
    },
    "event_seq_to": {
      "type": "integer",
      "description": "Inclusive event sequence upper bound."
    },
    "event_time_from": {
      "type": "string",
      "description": "Inclusive timezone-qualified ISO 8601 event-time lower bound."
    },
    "event_time_to": {
      "type": "string",
      "description": "Inclusive timezone-qualified ISO 8601 event-time upper bound."
    }
  },
  "required": [
    "query"
  ]
}"#;

/// The `session_event_search` parameter table (dsh 0.4.0
/// catalog-verbatim).
pub const SESSION_EVENT_SEARCH_PARAMETERS_JSON: &str = r#"{
  "type": "object",
  "properties": {
    "session_id": {
      "type": "string",
      "description": "Target session id. Omit for the current session."
    },
    "query": {
      "type": "string",
      "description": "Full-text query over the target session. Every word must appear in the text, ignoring case; quote words to match them as one phrase."
    },
    "fields": {
      "type": "array",
      "description": "Fields to search: session titles, user prompts, assistant responses, assistant thinking, tool calls, or tool results. Omit for the default fields. A field this deployment does not index is skipped; asking only for unindexed fields is an error that lists the indexed ones.",
      "items": {
        "type": "string",
        "enum": [
          "title",
          "prompt",
          "response",
          "thinking",
          "tool-call",
          "tool-result"
        ]
      }
    },
    "seq_from": {
      "type": "integer",
      "description": "Inclusive event sequence lower bound."
    },
    "seq_to": {
      "type": "integer",
      "description": "Inclusive event sequence upper bound."
    },
    "time_from": {
      "type": "string",
      "description": "Inclusive timezone-qualified ISO 8601 event-time lower bound."
    },
    "time_to": {
      "type": "string",
      "description": "Inclusive timezone-qualified ISO 8601 event-time upper bound."
    }
  },
  "required": [
    "query"
  ]
}"#;
