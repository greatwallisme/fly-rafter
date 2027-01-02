use super::*;

use std::sync::Mutex;

use crate::fs_domain::{FsDomainConfig, StandingPolicy};
use crate::observation::ObservedStateGate;
use crate::tools::Seams;

/// One unique scratch directory per test (cleaned on drop).
struct Scratch(std::path::PathBuf);

impl Scratch {
    fn new(tag: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fr-apply-patch-{tag}-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4().simple()
        ));
        std::fs::create_dir_all(&dir).expect("scratch dir creates");
        Self(dir)
    }

    fn path(&self, name: &str) -> String {
        self.0.join(name).to_string_lossy().into_owned()
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The standing policy over one fixed value.
struct FixedPolicy(Value);

impl StandingPolicy for FixedPolicy {
    fn resolve(&self, _session: Option<&str>) -> Result<Value, String> {
        Ok(self.0.clone())
    }
}

/// The scripted cross-plugin seam: fixed standing policy, approval word,
/// and session directory.
struct ScriptSeams {
    policy: Option<Value>,
    workdir: String,
    captures: Mutex<Vec<String>>,
}

impl crate::tools::PolicySeam for ScriptSeams {
    fn resolve_policy(&self, _session: Option<&str>) -> Result<Option<Value>, String> {
        Ok(self.policy.clone())
    }
}

impl crate::tools::ApprovalSeam for ScriptSeams {
    fn request(&self, _ask: &fr_sandbox::escalation::EscalationAsk) -> Result<String, String> {
        Ok("allowed-once".to_owned())
    }
}

impl Seams for ScriptSeams {
    fn terminals(&self) -> Option<&dyn crate::tools::TerminalSeams> {
        None
    }

    fn attachments(&self) -> Option<&dyn crate::tools::AttachmentSeam> {
        None
    }

    fn llm(&self) -> Option<&dyn crate::tools::LlmSeam> {
        None
    }

    fn route_header(&self) -> Option<&dyn crate::tools::RouteHeaderSeam> {
        None
    }

    fn policy(&self) -> &dyn crate::tools::PolicySeam {
        self
    }

    fn approval(&self) -> &dyn crate::tools::ApprovalSeam {
        self
    }

    fn shell_resolve(&self, _shell: &str, _request: &Value) -> Result<Value, String> {
        Err("unused".to_owned())
    }

    fn shell_start(
        &self,
        _shell: &str,
        _spec: &Value,
        _command: &str,
        _owner: Option<&str>,
        _call_id: &str,
        _root_call_id: &str,
        _escalation_modes: &[&str],
    ) -> Result<(String, String), String> {
        Err("unused".to_owned())
    }

    fn shell_result(&self, _job_id: &str) -> Result<Value, String> {
        Err("unused".to_owned())
    }

    fn jobs_wait(
        &self,
        _id: &str,
        _timeout_ms: f64,
        _caller: Option<&str>,
    ) -> Result<Value, String> {
        Err("unused".to_owned())
    }

    fn jobs_list(&self, _caller: Option<&str>) -> Result<Value, String> {
        Ok(json!([]))
    }

    fn jobs_get(&self, _id: &str, _caller: Option<&str>) -> Result<Value, String> {
        Err("unknown job".to_owned())
    }

    fn jobs_read(&self, _id: &str, _caller: Option<&str>) -> Result<Value, String> {
        Err("unused".to_owned())
    }

    fn jobs_kill(
        &self,
        _id: &str,
        _caller: Option<&str>,
        _reason: Option<&str>,
    ) -> Result<String, String> {
        Err("unused".to_owned())
    }

    fn jobs_remove(&self, _id: &str, _caller: Option<&str>) -> Result<(), String> {
        Err("unused".to_owned())
    }

    fn working_directory_ensure(&self, _agent: &str) -> Result<String, String> {
        Ok(self.workdir.clone())
    }

    fn working_directory_set(&self, _agent: &str, _path: &str) -> Result<String, String> {
        Ok(self.workdir.clone())
    }

    fn shell_env_collect(
        &self,
        _agent: Option<&str>,
    ) -> Result<crate::shell_env::FrozenEnv, String> {
        Err("unused".to_owned())
    }

    fn capture_before(&self, _session: Option<&str>, path: &str) -> Result<(), String> {
        self.captures
            .lock()
            .expect("captures")
            .push(path.to_owned());
        Ok(())
    }

    fn subprocess_spawn(&self, _spec: &Value) -> Result<String, String> {
        Err("unused".to_owned())
    }

    fn subprocess_read(&self, _handle: &str, _stream: &str, _from: u64) -> Result<Value, String> {
        Err("unused".to_owned())
    }

    fn subprocess_wait(&self, _handle: &str, _timeout_ms: f64) -> Result<Value, String> {
        Err("unused".to_owned())
    }

    fn subprocess_dispose(&self, _handle: &str) -> Result<(), String> {
        Err("unused".to_owned())
    }

    fn subprocess_resolve_executable(&self, _command: &str) -> Result<String, String> {
        Err("unused".to_owned())
    }

    fn spill_store_save_text(&self, _save: &Value) -> Result<Option<Value>, String> {
        Err("unused".to_owned())
    }
}

/// One composed fixture: scratch dir, fs domain, gate, and seams.
struct Fixture {
    scratch: Scratch,
    fs: FsDomain,
    gate: ObservedStateGate,
    seams: ScriptSeams,
}

impl Fixture {
    fn new(tag: &str, observation_enabled: bool) -> Self {
        let scratch = Scratch::new(tag);
        let root = scratch.path("");
        let config = FsDomainConfig {
            cwd: root.clone(),
            diff_basis_max_bytes: crate::fsio::DEFAULT_DIFF_BASIS_MAX_BYTES,
        };
        let fs = FsDomain::new(
            config,
            Box::new(FixedPolicy(json!({
                "mode": "danger-full-access",
                "workspace_root": root,
            }))),
            Some("danger-full-access".to_owned()),
        );
        let workdir = scratch.path("");
        Self {
            scratch,
            fs,
            gate: ObservedStateGate::new(observation_enabled),
            seams: ScriptSeams {
                policy: Some(json!({
                    "mode": "danger-full-access",
                    "workspace_root": workdir,
                })),
                workdir,
                captures: Mutex::new(Vec::new()),
            },
        }
    }

    fn deps(&self) -> FsToolDeps<'_> {
        FsToolDeps {
            fs: &self.fs,
            gate: &self.gate,
            seams: &self.seams,
            advertised: false,
        }
    }

    fn call(&self, patch: &str) -> Result<Value, BodyError> {
        execute(&self.deps(), &json!({ "input": patch }), "c1", Some("s1"))
    }
}

#[test]
fn apply_patch_adds_updates_deletes_and_moves_files() {
    let fixture = Fixture::new("round-trip", false);
    std::fs::write(fixture.scratch.path("old.txt"), "one\ntwo\n").expect("seed");
    std::fs::write(fixture.scratch.path("drop.txt"), "gone\n").expect("seed");
    let patch = [
        "*** Begin Patch",
        "*** Add File: new.txt",
        "+hello",
        "*** Update File: old.txt",
        "*** Move to: moved.txt",
        "@@",
        " one",
        "-two",
        "+three",
        "*** Delete File: drop.txt",
        "*** End Patch",
    ]
    .join("\n");
    let value = fixture.call(&patch).expect("the patch commits");
    assert_eq!(value["phase"], json!("commit"));
    assert_eq!(value["cancelled"], json!(false));
    assert_eq!(value["operations"].as_array().expect("ops").len(), 3);
    assert_eq!(value["operations"][0]["status"], json!("completed"));
    assert_eq!(value["operations"][0]["kind"], json!("add"));
    assert_eq!(value["operations"][1]["status"], json!("completed"));
    assert_eq!(value["operations"][1]["kind"], json!("move"));
    assert!(value["operations"][1]["destination"].as_str().is_some());
    assert_eq!(value["operations"][2]["status"], json!("completed"));
    assert_eq!(value["operations"][2]["kind"], json!("delete"));
    assert_eq!(
        std::fs::read_to_string(fixture.scratch.path("new.txt")).expect("new file"),
        "hello\n"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.scratch.path("moved.txt")).expect("moved file"),
        "one\nthree\n"
    );
    assert!(!std::path::Path::new(&fixture.scratch.path("old.txt")).exists());
    assert!(!std::path::Path::new(&fixture.scratch.path("drop.txt")).exists());
    assert_eq!(
        value["affectedPaths"].as_array().expect("affected").len(),
        4,
        "the move reports both destination and source paths"
    );

    let rendered = render(&json!({}), &value).expect("render");
    let text = rendered[0]["text"].as_str().expect("text");
    assert!(
        text.starts_with("Success. Updated the following files:\nA "),
        "{text}"
    );
    assert!(text.contains("\nM "), "{text}");
    assert!(text.contains("\nD "), "{text}");

    let meta = presentation_meta(&json!({}), &value).expect("meta");
    assert_eq!(meta["stopped"], json!(false));
    let diffs = meta["diffs"].as_array().expect("diffs");
    assert!(
        diffs.iter().any(|diff| {
            diff["path"]
                .as_str()
                .is_some_and(|path| path.ends_with("old.txt"))
                && diff["newText"] == json!("")
        }),
        "a creation stores no diff and the moved source reports its removal: {diffs:?}"
    );
    assert!(
        !diffs.iter().any(|diff| {
            diff["path"]
                .as_str()
                .is_some_and(|path| path.ends_with("new.txt") || path.ends_with("moved.txt"))
        }),
        "creations store no diff: {diffs:?}"
    );
}

#[test]
fn apply_patch_rejects_a_bad_hunk_without_changing_anything() {
    let fixture = Fixture::new("preflight", false);
    std::fs::write(fixture.scratch.path("a.txt"), "alpha\n").expect("seed");
    let patch = [
        "*** Begin Patch",
        "*** Add File: created.txt",
        "+never",
        "*** Update File: a.txt",
        "@@",
        "-missing",
        "+x",
        "*** End Patch",
    ]
    .join("\n");
    let error = fixture.call(&patch).expect_err("preflight refuses");
    assert_eq!(error.code.as_deref(), Some("FS_PATCH_MISMATCH"));
    assert_eq!(error.name, "FsError");
    assert!(
        error
            .message
            .starts_with("Patch rejected before any change (1 problems):\n- operation 2 (update "),
        "{}",
        error.message
    );
    assert!(
        !std::path::Path::new(&fixture.scratch.path("created.txt")).exists(),
        "a rejected patch changes nothing"
    );
    assert_eq!(
        std::fs::read_to_string(fixture.scratch.path("a.txt")).expect("unchanged"),
        "alpha\n"
    );
}

#[test]
fn apply_patch_reports_syntax_errors_as_patch_tool_errors() {
    let fixture = Fixture::new("syntax", false);
    let error = fixture.call("not a patch").expect_err("syntax refuses");
    assert_eq!(error.code.as_deref(), Some("PATCH_SYNTAX"));
    assert_eq!(error.name, "PatchToolError");
    assert!(error.message.contains("Expected '*** Begin Patch'"));
}

#[test]
fn apply_patch_refuses_symlink_sources_in_preflight() {
    let fixture = Fixture::new("symlink", false);
    std::fs::write(fixture.scratch.path("real.txt"), "body\n").expect("seed");
    #[cfg(unix)]
    std::os::unix::fs::symlink(
        fixture.scratch.path("real.txt"),
        fixture.scratch.path("link.txt"),
    )
    .expect("symlink");
    #[cfg(unix)]
    {
        let patch = [
            "*** Begin Patch",
            "*** Delete File: link.txt",
            "*** End Patch",
        ]
        .join("\n");
        let error = fixture
            .call(&patch)
            .expect_err("the symlink source refuses");
        assert_eq!(error.code.as_deref(), Some("PATCH_SYMLINK_SOURCE"));
        assert_eq!(error.name, "PatchToolError");
        assert!(error.message.contains("path is a symbolic link"));
        assert!(std::path::Path::new(&fixture.scratch.path("real.txt")).exists());
    }
}

#[test]
fn apply_patch_observation_policy_is_off_by_default_and_guards_when_enabled() {
    let patch = [
        "*** Begin Patch",
        "*** Update File: a.txt",
        "@@",
        "-alpha",
        "+beta",
        "*** End Patch",
    ]
    .join("\n");
    let disabled = Fixture::new("policy-off", false);
    std::fs::write(disabled.scratch.path("a.txt"), "alpha\n").expect("seed");
    let value = disabled
        .call(&patch)
        .expect("the default deployment edits without a prior read");
    assert_eq!(value["operations"][0]["status"], json!("completed"));
    assert_eq!(
        std::fs::read_to_string(disabled.scratch.path("a.txt")).expect("edited"),
        "beta\n"
    );

    let enabled = Fixture::new("policy-on", true);
    std::fs::write(enabled.scratch.path("a.txt"), "alpha\n").expect("seed");
    let error = enabled
        .call(&patch)
        .expect_err("the enabled observation policy requires a prior read");
    assert_eq!(error.code.as_deref(), Some("FS_NOT_OBSERVED"));
    assert_eq!(
        std::fs::read_to_string(enabled.scratch.path("a.txt")).expect("unchanged"),
        "alpha\n"
    );
}

#[test]
fn apply_patch_stops_at_the_first_commit_failure_without_rollback() {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let fixture = Fixture::new("stop", false);
        let locked = fixture.scratch.path("locked");
        std::fs::create_dir_all(&locked).expect("locked dir");
        std::fs::write(format!("{locked}/b.txt"), "b\n").expect("seed");
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o555))
            .expect("lock dir");
        let patch = [
            "*** Begin Patch",
            "*** Add File: a.txt",
            "+first",
            "*** Add File: locked/b.txt",
            "+second",
            "*** Add File: c.txt",
            "+third",
            "*** End Patch",
        ]
        .join("\n");
        let value = fixture.call(&patch).expect("the commit stops with a value");
        let operations = value["operations"].as_array().expect("ops");
        assert_eq!(operations[0]["status"], json!("completed"));
        assert_eq!(operations[1]["status"], json!("failed"));
        assert_eq!(operations[2]["status"], json!("skipped"));
        assert_eq!(
            std::fs::read_to_string(fixture.scratch.path("a.txt")).expect("first committed"),
            "first\n"
        );
        assert!(
            !std::path::Path::new(&fixture.scratch.path("c.txt")).exists(),
            "later operations stay skipped"
        );
        let rendered = render(&json!({}), &value).expect("render");
        let text = rendered[0]["text"].as_str().expect("text");
        assert!(
            text.starts_with("Patch stopped after 1 of 3 operations."),
            "{text}"
        );
        assert!(text.contains("Failed:"), "{text}");
        assert!(text.contains("Not executed:"), "{text}");
        let meta = presentation_meta(&json!({}), &value).expect("meta");
        assert_eq!(meta["stopped"], json!(true));
        let _ = std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755));
    }
}

#[test]
fn apply_patch_present_call_previews_the_operations() {
    let patch = [
        "*** Begin Patch",
        "*** Add File: a.txt",
        "+one",
        "*** Update File: b.txt",
        "@@",
        "-old",
        "+new",
        "*** End Patch",
    ]
    .join("\n");
    let view = present_call(&json!({ "input": patch }));
    assert_eq!(view["card"], json!("diff"));
    assert_eq!(view["title"], json!("Apply patch (2 files)"));
    assert_eq!(view["diffs"].as_array().expect("diffs").len(), 2);
    assert_eq!(view["locations"].as_array().expect("locations").len(), 2);
    assert_eq!(present_call(&json!({ "input": "bad" })), Value::Null);
}

#[test]
fn apply_patch_present_result_reads_the_stopped_flag() {
    let result = json!({
        "isError": false,
        "content": [{ "type": "text", "text": "ok" }],
        "meta": {
            "diffs": [{ "path": "/a", "oldText": "old", "newText": "new" }],
            "stopped": true,
        },
    });
    let view = present_result(&json!({}), &result).expect("diff card");
    assert_eq!(view["title"], json!("Apply patch (stopped)"));
    let errored = json!({ "isError": true, "content": [] });
    assert!(present_result(&json!({}), &errored).is_none());
}

#[test]
fn apply_patch_registration_pins_the_faces() {
    let row = crate::plugin_shell::apply_patch_registration(true);
    assert_eq!(row["name"], json!("apply_patch"));
    assert_eq!(
        row["description"],
        json!(crate::catalog_gen::APPLY_PATCH_DESCRIPTION)
    );
    assert_eq!(
        row["parameters"],
        crate::schema::apply_patch_parameters(true)
    );
    assert_eq!(
        row["output"]["schema"],
        crate::schema::apply_patch_output_schema()
    );
    assert_eq!(
        row["output"]["render"]["method"],
        json!(crate::service::METHOD_APPLY_PATCH_RENDER)
    );
    assert_eq!(
        row["execute"]["method"],
        json!(crate::service::METHOD_APPLY_PATCH_EXECUTE)
    );
    assert_eq!(
        row["presentCall"]["method"],
        json!(crate::service::METHOD_APPLY_PATCH_PRESENT_CALL)
    );
    assert_eq!(
        row["presentResult"]["method"],
        json!(crate::service::METHOD_APPLY_PATCH_PRESENT_RESULT)
    );
    assert_eq!(
        row["output"]["presentationMeta"]["method"],
        json!(crate::service::METHOD_APPLY_PATCH_PRESENTATION_META)
    );
    assert_eq!(
        row["guidance"],
        json!({
            "order": 1350.0,
            "text": crate::catalog_gen::APPLY_PATCH_SECTION_TEXT,
        })
    );
    assert!(row.get("isConcurrencySafe").is_none());
}
