// Rust guideline compliant 2026-11-26
//! The `present` tool (dsh `@deepseek-ai/dsh-tool-present`, the M5 web
//! deliverables declaration; PRD 19.2 entry 60 lifts the 19.1 exclusion).
//!
//! The dsh `apply` registers one tool and one `tools/result` listener: the
//! body validates the files and stashes the delivery on the execution
//! object, and the listener appends `deliverables/presented` once the final
//! result is not an error. The fr composition has no execution object to
//! hold the stash (the tool body is one wire call), so the body both
//! validates and appends: the append lands after the last validation, which
//! is the dsh listener's timing once the call succeeded (a later enclosing
//! program failure still does not revoke an already completed declaration —
//! the dsh README invariant, preserved because the append is already
//! durable).
//!
//! Every refusal text is the dsh source's, verbatim.

use serde_json::{Value, json};

use fr_wire::event::event_type;

use crate::fs_domain::FsDomain;
use crate::tools::BodyError;

/// The durable declaration event (dsh `deliverables/presented`).
pub const PRESENTED_EVENT: &str = event_type::DELIVERABLES_PRESENTED;

/// The `turnBoundary` projection key the open-turn check reads (the dsh
/// `ctx.sessionProjections.stateOf(session, 'turnBoundary')`).
pub const TURN_BOUNDARY_KEY: &str = "turnBoundary";

/// The dsh `Config.maxFiles` default (the dsh base bundle sets none).
pub const DEFAULT_MAX_FILES: u64 = 8;

/// The working-directory and projection reads the body needs.
pub trait PresentSeams: Send + Sync {
    /// The working-directory `ensure` (dsh
    /// `ctx.workingDirectory.ensure(exec.agent)`).
    ///
    /// # Errors
    ///
    /// The working-directory failure family.
    fn working_directory_ensure(&self, agent: &str) -> Result<String, String>;

    /// Reads one projection state (dsh `ctx.sessionProjections.stateOf`);
    /// `None` when the key is unregistered.
    ///
    /// # Errors
    ///
    /// The projection relay failure.
    fn projection_state(&self, session: &str, key: &str) -> Result<Option<Value>, String>;

    /// Appends one durable event to the owning session (dsh
    /// `session.append`).
    ///
    /// # Errors
    ///
    /// The persistence refusal.
    fn append(&self, session: &str, event_type: &str, data: &Value) -> Result<(), String>;
}

/// The `present` body (dsh's `execute` plus the listener's append).
pub struct PresentTool {
    /// The per-call file ceiling (dsh `Config.maxFiles`).
    pub max_files: u64,
    fs: std::sync::Arc<FsDomain>,
    seams: Box<dyn PresentSeams>,
}

impl std::fmt::Debug for PresentTool {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("PresentTool")
            .field("max_files", &self.max_files)
            .finish_non_exhaustive()
    }
}

impl PresentTool {
    /// Assembles the tool over the fs domain and the seam set.
    #[must_use]
    pub fn new(max_files: u64, fs: std::sync::Arc<FsDomain>, seams: Box<dyn PresentSeams>) -> Self {
        Self {
            max_files: max_files.max(1),
            fs,
            seams,
        }
    }

    /// Validates one call and appends the declaration it announces.
    ///
    /// # Errors
    ///
    /// Every refusal is the dsh source text.
    pub fn execute(
        &self,
        arguments: &Value,
        agent: Option<&str>,
        call_id: &str,
    ) -> Result<Value, BodyError> {
        let Some(agent) = agent else {
            return Err(BodyError::plain("present requires an agent Session"));
        };
        let boundary = self
            .seams
            .projection_state(agent, TURN_BOUNDARY_KEY)
            .map_err(BodyError::plain)?;
        let Some(turn) = open_turn(boundary.as_ref()) else {
            return Err(BodyError::plain("present requires an open turn"));
        };
        let requested = parse_files(arguments)?;
        let ceiling = usize::try_from(self.max_files).unwrap_or(usize::MAX);
        if requested.is_empty() || requested.len() > ceiling {
            return Err(BodyError::plain(format!(
                "present accepts 1 to {} files",
                self.max_files
            )));
        }
        let cwd = self
            .seams
            .working_directory_ensure(agent)
            .map_err(BodyError::plain)?;
        let mut files: Vec<Value> = Vec::with_capacity(requested.len());
        for (path, description) in requested {
            let target = self
                .fs
                .resolve(&path, Some(&cwd))
                .map_err(|error| BodyError::plain(error.message))?;
            let entry = self
                .fs
                .lstat(&path, Some(&cwd))
                .map_err(|error| BodyError::plain(error.message))?;
            // The dsh check is `entry !== undefined && entry.type !== 'file'`:
            // any non-file path entry (a directory, a symlink) refuses, and an
            // absent entry falls through to the resolve/stat pair below.
            if entry
                .as_ref()
                .is_some_and(|entry| entry.kind != crate::fs_types::FsPathKind::File)
            {
                return Err(BodyError::plain(format!(
                    "Cannot present {path}: not a regular file"
                )));
            }
            let info = self
                .fs
                .stat(&target)
                .map_err(|error| BodyError::plain(error.message))?;
            let Some(info) = info else {
                return Err(BodyError {
                    code: Some("FS_NOT_FOUND".to_owned()),
                    name: "FsError".to_owned(),
                    message: format!(
                        "Cannot present {path}: file not found. Check the path, create the file if needed, and retry."
                    ),
                });
            };
            if info.kind != crate::fs_types::FsKind::File {
                return Err(BodyError::plain(format!(
                    "Cannot present {path}: not a regular file"
                )));
            }
            let mut file = json!({ "path": FsDomain::process_path(&target) });
            if let Some(description) = description {
                file["description"] = json!(description);
            }
            files.push(file);
        }
        let data = json!({ "turn": turn, "callId": call_id, "files": files });
        self.seams
            .append(agent, PRESENTED_EVENT, &data)
            .map_err(BodyError::plain)?;
        Ok(json!({ "turn": turn, "files": files }))
    }

    /// The result render (dsh `output.render`: one `Presented <path>` line
    /// per file).
    #[must_use]
    pub fn render(value: &Value) -> Value {
        let lines: Vec<String> = value
            .get("files")
            .and_then(Value::as_array)
            .map(|files| {
                files
                    .iter()
                    .filter_map(|file| file.get("path").and_then(Value::as_str))
                    .map(|path| format!("Presented {path}"))
                    .collect()
            })
            .unwrap_or_default();
        json!([{ "type": "text", "text": lines.join("\n") }])
    }
}

/// The `turnBoundary` fold's open-turn judgment (dsh:
/// `boundary !== undefined && boundary.openTurnStartSeq !== null`, with
/// `lastTurn` naming the turn).
fn open_turn(boundary: Option<&Value>) -> Option<i64> {
    let boundary = boundary?;
    let open = boundary.get("openTurnStartSeq")?;
    if open.is_null() {
        return None;
    }
    boundary.get("lastTurn").and_then(Value::as_i64)
}

/// The `files` argument (the dsh `defineTool` schema's typed shape: a
/// non-empty array of `{path, description?}` objects).
fn parse_files(arguments: &Value) -> Result<Vec<(String, Option<String>)>, BodyError> {
    let Some(files) = arguments.get("files").and_then(Value::as_array) else {
        return Err(BodyError::plain("present requires a files array"));
    };
    let mut parsed: Vec<(String, Option<String>)> = Vec::with_capacity(files.len());
    for file in files {
        let Some(path) = file.get("path").and_then(Value::as_str) else {
            return Err(BodyError::plain("present requires a string file path"));
        };
        if path.trim().is_empty() {
            return Err(BodyError::plain("present requires a non-empty file path"));
        }
        let description = file
            .get("description")
            .and_then(Value::as_str)
            .map(str::to_owned);
        parsed.push((path.to_owned(), description));
    }
    Ok(parsed)
}

#[cfg(test)]
mod tests {
    use super::{DEFAULT_MAX_FILES, PRESENTED_EVENT, PresentSeams, PresentTool};
    use crate::fs_domain::{FsDomain, FsDomainConfig, StandingPolicy};
    use serde_json::{Value, json};
    use std::sync::{Arc, Mutex};

    /// The standing policy over one fixed value (the test seam).
    struct FixedPolicy(Value);

    impl StandingPolicy for FixedPolicy {
        fn resolve(&self, _session: Option<&str>) -> Result<Value, String> {
            Ok(self.0.clone())
        }
    }

    /// A scratch directory removed on drop.
    struct Scratch(std::path::PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let path = std::env::temp_dir().join(format!(
                "fr-present-{tag}-{}-{}",
                std::process::id(),
                std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .expect("clock")
                    .as_nanos()
            ));
            std::fs::create_dir_all(&path).expect("scratch");
            Self(path)
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// The scripted seams: one mutable turn boundary plus an append log.
    struct ScriptSeams {
        boundary: Mutex<Option<Value>>,
        appended: Mutex<Vec<(String, String, Value)>>,
        cwd: String,
    }

    impl PresentSeams for ScriptSeams {
        fn working_directory_ensure(&self, _agent: &str) -> Result<String, String> {
            Ok(self.cwd.clone())
        }

        fn projection_state(&self, _session: &str, key: &str) -> Result<Option<Value>, String> {
            assert_eq!(key, super::TURN_BOUNDARY_KEY);
            Ok(self.boundary.lock().expect("boundary").clone())
        }

        fn append(&self, session: &str, event_type: &str, data: &Value) -> Result<(), String> {
            self.appended.lock().expect("appended").push((
                session.to_owned(),
                event_type.to_owned(),
                data.clone(),
            ));
            Ok(())
        }
    }

    /// A rig over one scratch root with whatever files the test wrote.
    struct Rig {
        scratch: Scratch,
        tool: PresentTool,
        seams: Arc<ScriptSeams>,
    }

    impl Rig {
        fn new(tag: &str, boundary: Option<Value>) -> Self {
            let scratch = Scratch::new(tag);
            let root = scratch.0.to_string_lossy().into_owned();
            let config = FsDomainConfig {
                cwd: root.clone(),
                diff_basis_max_bytes: crate::fsio::DEFAULT_DIFF_BASIS_MAX_BYTES,
            };
            let fs = Arc::new(FsDomain::new(
                config,
                Box::new(FixedPolicy(
                    json!({ "mode": "danger-full-access", "workspace_root": root }),
                )),
                Some("danger-full-access".to_owned()),
            ));
            let seams = Arc::new(ScriptSeams {
                boundary: Mutex::new(boundary),
                appended: Mutex::new(Vec::new()),
                cwd: root,
            });
            let tool = PresentTool::new(
                DEFAULT_MAX_FILES,
                fs,
                Box::new(SharedSeams(Arc::clone(&seams))),
            );
            Self {
                scratch,
                tool,
                seams,
            }
        }

        fn write(&self, name: &str, body: &str) -> String {
            let path = self.scratch.0.join(name);
            std::fs::write(&path, body).expect("write");
            path.to_string_lossy().into_owned()
        }

        fn appended(&self) -> Vec<(String, String, Value)> {
            self.seams.appended.lock().expect("appended").clone()
        }
    }

    /// The decker that lets the rig hold the arc while the tool owns the
    /// trait object.
    struct SharedSeams(Arc<ScriptSeams>);

    impl PresentSeams for SharedSeams {
        fn working_directory_ensure(&self, agent: &str) -> Result<String, String> {
            self.0.working_directory_ensure(agent)
        }

        fn projection_state(&self, session: &str, key: &str) -> Result<Option<Value>, String> {
            self.0.projection_state(session, key)
        }

        fn append(&self, session: &str, event_type: &str, data: &Value) -> Result<(), String> {
            self.0.append(session, event_type, data)
        }
    }

    /// The open-turn boundary value the success paths need.
    fn open_boundary() -> Value {
        json!({ "openTurnStartSeq": 7, "lastTurn": 2 })
    }

    fn args(files: &Value) -> Value {
        json!({ "files": files })
    }

    /// Every refusal text the dsh source spells out.
    #[test]
    fn the_refusal_texts_are_the_dsh_source_verbs() {
        let rig = Rig::new("refusals", None);
        let path = rig.write("a.txt", "x");
        let error =
            |outcome: Result<Value, crate::tools::BodyError>| outcome.expect_err("refuses").message;
        assert_eq!(
            error(
                rig.tool
                    .execute(&args(&json!([{ "path": path }])), None, "c1")
            ),
            "present requires an agent Session"
        );
        assert_eq!(
            error(
                rig.tool
                    .execute(&args(&json!([{ "path": path }])), Some("s1"), "c1")
            ),
            "present requires an open turn"
        );
        let closed = Rig::new(
            "closed",
            Some(json!({ "openTurnStartSeq": null, "lastTurn": 2 })),
        );
        let path = closed.write("a.txt", "x");
        assert_eq!(
            error(
                closed
                    .tool
                    .execute(&args(&json!([{ "path": path }])), Some("s1"), "c1")
            ),
            "present requires an open turn"
        );
        let open = Rig::new("count", Some(open_boundary()));
        let path = open.write("a.txt", "x");
        assert_eq!(
            error(open.tool.execute(&args(&json!([])), Some("s1"), "c1")),
            format!("present accepts 1 to {DEFAULT_MAX_FILES} files")
        );
        assert_eq!(
            error(
                open.tool
                    .execute(&args(&json!([{ "path": "   " }])), Some("s1"), "c1")
            ),
            "present requires a non-empty file path"
        );
        assert_eq!(
            error(open.tool.execute(
                &args(&json!([{ "path": open.scratch.0.to_string_lossy() }])),
                Some("s1"),
                "c1"
            )),
            format!(
                "Cannot present {}: not a regular file",
                open.scratch.0.to_string_lossy()
            )
        );
        let _ = path;
        // The argument-shape refusals the dsh schema cannot express.
        assert_eq!(
            error(open.tool.execute(&json!({}), Some("s1"), "c1")),
            "present requires a files array"
        );
        assert_eq!(
            error(open.tool.execute(
                &args(&json!([{ "description": "no path" }])),
                Some("s1"),
                "c1"
            )),
            "present requires a string file path"
        );
    }

    /// One successful call appends exactly one `deliverables/presented`
    /// record carrying the open turn, the call id, and the canonical
    /// absolute paths (relative arguments resolve against the cwd).
    #[test]
    fn a_successful_call_appends_the_declaration_with_absolute_paths() {
        let rig = Rig::new("success", Some(open_boundary()));
        let absolute = rig.write("report.md", "# report");
        let _relative = rig.write("relative.txt", "x");
        let value = rig
            .tool
            .execute(
                &args(&json!([
                    { "path": absolute, "description": "the report" },
                    { "path": "relative.txt" },
                ])),
                Some("s1"),
                "call-9",
            )
            .expect("presents");
        assert_eq!(value["turn"], json!(2));
        let files = value["files"].as_array().expect("files");
        assert_eq!(files.len(), 2);
        assert_eq!(files[0]["path"], json!(absolute));
        assert_eq!(files[0]["description"], json!("the report"));
        assert!(
            files[1]["path"]
                .as_str()
                .expect("path")
                .ends_with("relative.txt"),
            "a relative path resolves to an absolute one"
        );
        let appended = rig.appended();
        assert_eq!(appended.len(), 1);
        let (session, event, data) = &appended[0];
        assert_eq!(session, "s1");
        assert_eq!(event, PRESENTED_EVENT);
        assert_eq!(data["turn"], json!(2));
        assert_eq!(data["callId"], json!("call-9"));
        assert_eq!(data["files"], value["files"]);
    }

    /// A missing file refuses with the dsh `FsError` code and text.
    #[test]
    fn a_missing_file_refuses_with_the_not_found_code() {
        let rig = Rig::new("missing", Some(open_boundary()));
        let error = rig
            .tool
            .execute(&args(&json!([{ "path": "nope.txt" }])), Some("s1"), "c1")
            .expect_err("refuses");
        assert_eq!(error.code.as_deref(), Some("FS_NOT_FOUND"));
        assert!(
            error
                .message
                .starts_with("Cannot present nope.txt: file not found."),
            "the message is the dsh source text: {}",
            error.message
        );
        assert!(rig.appended().is_empty(), "a refusal appends nothing");
    }

    /// The render is one `Presented <path>` line per file.
    #[test]
    fn the_render_lists_one_presented_line_per_file() {
        let rendered = PresentTool::render(&json!({
            "turn": 1,
            "files": [{ "path": "/a.md" }, { "path": "/b.pdf" }],
        }));
        assert_eq!(rendered[0]["type"], json!("text"));
        assert_eq!(
            rendered[0]["text"],
            json!("Presented /a.md\nPresented /b.pdf")
        );
    }
}
