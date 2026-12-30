// Rust guideline compliant 2026-12-30
//! The client-safe listing vocabulary (dsh
//! `subagent/src/control-types.ts` and
//! `tool-subagent-control/list-agents.ts` 1:1).
//!
//! Covers the recursive catalog row projection, the model-facing
//! `list_agents` entry shape, and the verbatim render lines.

use serde_json::{Value, json};

use crate::catalog::CatalogEntry;
use crate::tool_texts_v4::ROOT_AGENT_NAME;

/// One projected continuable child row (one-shot and external children
/// are filtered out: they cannot be continued, so the model never
/// selects them — dsh `project`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChildRow {
    /// The durable child session id.
    pub id: String,
    /// The child's sibling name in its creator's catalog.
    pub name: Option<String>,
    /// The child's slash-separated path from the root.
    pub path: Option<String>,
    /// The durable creation label.
    pub label: String,
    /// Turn activity without exposing whether the child is loaded.
    pub status: &'static str,
    /// The catalog parent (descendants only).
    pub parent: Option<String>,
    /// The edge distance from the requested root (descendants only).
    pub depth: Option<u64>,
}

/// One branch diagnostic row (dsh `SubagentListEntry` diagnostic arm).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiagnosticRow {
    /// The candidate's session id.
    pub id: String,
    /// The candidate's slash-separated path from the root, when named.
    pub path: Option<String>,
    /// `corrupt`: invalid or conflicting session data; `unavailable`:
    /// could not be read; `unsupported`: unknown catalog mode (its
    /// readable catalog is still traversed).
    pub reason: &'static str,
    /// The catalog parent (descendants only).
    pub parent: Option<String>,
    /// The edge distance from the requested root (descendants only).
    pub depth: Option<u64>,
}

/// The projected row union served to the service listing faces.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Row {
    /// A continuable child row.
    Child(ChildRow),
    /// A branch diagnostic row.
    Diagnostic(DiagnosticRow),
}

/// Projects one direct-child catalog entry, or omits it (dsh `project`).
#[must_use]
pub fn project_child(
    entry: &CatalogEntry,
    status: &'static str,
    position: Option<(&str, u64, Option<&str>)>,
) -> Option<Row> {
    if entry.mode != "continuable" {
        return None;
    }
    let (parent, depth, path) = match position {
        Some((parent, depth, parent_path)) => {
            let path = parent_path.and_then(|parent_path| {
                entry
                    .name
                    .as_deref()
                    .map(|name| crate::names::join_path(parent_path, name))
            });
            (Some(parent.to_owned()), Some(depth), path)
        }
        None => (None, None, None),
    };
    Some(Row::Child(ChildRow {
        id: entry.id.clone(),
        name: entry.name.clone(),
        path,
        label: entry.label.clone().unwrap_or_default(),
        status,
        parent,
        depth,
    }))
}

/// The model-facing name of one listing row (dsh `entry.path ?? entry.id`).
#[must_use]
pub fn row_name(row: &Row) -> String {
    match row {
        Row::Child(child) => child.path.clone().unwrap_or_else(|| child.id.clone()),
        Row::Diagnostic(diagnostic) => diagnostic
            .path
            .clone()
            .unwrap_or_else(|| diagnostic.id.clone()),
    }
}

/// The model-facing `list_agents` row projection (dsh `list-agents.ts` `project`).
///
/// Diagnostics report their reason as status, non-continuable children
/// are omitted, and continuable rows carry the status and label.
#[must_use]
pub fn list_agents_entry(row: &Row, running: bool) -> Option<Value> {
    match row {
        Row::Diagnostic(diagnostic) => Some(json!({
            "name": row_name(row),
            "status": diagnostic.reason,
        })),
        Row::Child(child) => {
            if child.status != "running" && child.status != "inactive" {
                return None;
            }
            let mut entry = json!({
                "name": row_name(row),
                "status": if running { "running" } else { "inactive" },
            });
            if !child.label.is_empty() {
                entry["description"] = json!(child.label);
            }
            Some(entry)
        }
    }
}

/// The model-facing `list_agents` root row (dsh `list-agents.ts`
/// `execute`: the root is always listed with the fixed description).
#[must_use]
pub fn root_entry(running: bool) -> Value {
    json!({
        "name": ROOT_AGENT_NAME,
        "status": if running { "running" } else { "inactive" },
        "description": "root agent",
    })
}

/// Renders the `list_agents` model-facing text (dsh `render`): the
/// capacity line followed by one `<name> [<status>] — <description>`
/// line per row.
#[must_use]
pub fn render_list_agents(value: &Value) -> String {
    let running = value.get("running").and_then(Value::as_u64).unwrap_or(0);
    let limit = value.get("limit").and_then(Value::as_u64).unwrap_or(0);
    let mut lines = vec![format!(
        "Subagent capacity: running={running}, limit={limit}"
    )];
    let entries = value
        .get("agents")
        .and_then(Value::as_array)
        .cloned()
        .unwrap_or_default();
    for entry in &entries {
        let name = entry
            .get("name")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let status = entry
            .get("status")
            .and_then(Value::as_str)
            .unwrap_or_default();
        let line = entry
            .get("description")
            .and_then(Value::as_str)
            .map_or_else(
                || format!("{name} [{status}]"),
                |description| format!("{name} [{status}] — {description}"),
            );
        lines.push(line);
    }
    lines.join("\n")
}

/// The tool output row for one projected entry (the service listing wire
/// shape the TUI reads; additive `name`/`path` fields for 0.4).
#[must_use]
pub fn output_row(row: &Row) -> Value {
    match row {
        Row::Diagnostic(diagnostic) => {
            let mut value = json!({
                "kind": "diagnostic",
                "id": diagnostic.id,
                "reason": diagnostic.reason,
            });
            if let Some(path) = &diagnostic.path {
                value["path"] = json!(path);
            }
            if let (Some(parent), Some(depth)) = (&diagnostic.parent, diagnostic.depth) {
                value["parent"] = json!(parent);
                value["depth"] = json!(depth);
            }
            value
        }
        Row::Child(child) => {
            let mut value = json!({
                "kind": "child",
                "id": child.id,
                "label": child.label,
                "status": child.status,
            });
            if let Some(name) = &child.name {
                value["name"] = json!(name);
            }
            if let Some(path) = &child.path {
                value["path"] = json!(path);
            }
            if let (Some(parent), Some(depth)) = (&child.parent, child.depth) {
                value["parent"] = json!(parent);
                value["depth"] = json!(depth);
            }
            value
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{
        CatalogEntry, DiagnosticRow, Row, list_agents_entry, project_child, render_list_agents,
        root_entry,
    };
    use serde_json::json;

    fn entry(id: &str, mode: &str, label: Option<&str>, name: Option<&str>) -> CatalogEntry {
        CatalogEntry {
            id: id.to_owned(),
            created_at: 0,
            mode: mode.to_owned(),
            label: label.map(str::to_owned),
            name: name.map(str::to_owned),
        }
    }

    #[test]
    fn one_shot_and_external_children_are_omitted() {
        assert!(
            project_child(&entry("a", "one-shot", Some("x"), None), "inactive", None).is_none()
        );
        assert!(
            project_child(&entry("b", "external", Some("x"), None), "inactive", None).is_none()
        );
        let row = project_child(
            &entry("c", "continuable", Some("research"), Some("reviewer")),
            "running",
            None,
        )
        .expect("the continuable row");
        let Row::Child(child) = row else {
            panic!("child");
        };
        assert_eq!(child.id, "c");
        assert_eq!(child.status, "running");
    }

    #[test]
    fn the_agent_entry_uses_the_path_or_id_and_the_label() {
        let row = project_child(
            &entry("c1", "continuable", Some("research"), Some("reviewer")),
            "inactive",
            Some(("root", 1, Some(""))),
        )
        .expect("row");
        assert_eq!(
            list_agents_entry(&row, false),
            Some(json!({
                "name": "reviewer",
                "status": "inactive",
                "description": "research",
            }))
        );
        let unnamed = project_child(
            &entry("c2", "continuable", None, None),
            "running",
            Some(("root", 1, Some(""))),
        )
        .expect("row");
        assert_eq!(
            list_agents_entry(&unnamed, true),
            Some(json!({ "name": "c2", "status": "running" }))
        );
        let nested = project_child(
            &entry("c3", "continuable", Some("deep"), Some("checker")),
            "inactive",
            Some(("reviewer", 2, Some("reviewer"))),
        )
        .expect("row");
        assert_eq!(
            list_agents_entry(&nested, false),
            Some(json!({
                "name": "reviewer/checker",
                "status": "inactive",
                "description": "deep",
            }))
        );
        let diagnostic = Row::Diagnostic(DiagnosticRow {
            id: "broken".to_owned(),
            path: Some("reviewer/broken".to_owned()),
            reason: "corrupt",
            parent: Some("reviewer".to_owned()),
            depth: Some(2),
        });
        assert_eq!(
            list_agents_entry(&diagnostic, false),
            Some(json!({ "name": "reviewer/broken", "status": "corrupt" }))
        );
    }

    #[test]
    fn the_render_lines_match_the_dsh_shapes_verbatim() {
        let value = json!({
            "running": 1,
            "limit": 8,
            "agents": [
                root_entry(false),
                { "name": "reviewer", "status": "running", "description": "research" },
                { "name": "agent-2", "status": "inactive" },
            ],
        });
        assert_eq!(
            render_list_agents(&value),
            "Subagent capacity: running=1, limit=8\n\
             lead [inactive] — root agent\n\
             reviewer [running] — research\n\
             agent-2 [inactive]"
        );
    }
}
