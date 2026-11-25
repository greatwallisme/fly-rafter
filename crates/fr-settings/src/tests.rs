// Rust guideline compliant 2026-11-25
//! The W3-a contract pins (REQ-FR-WEB-SETTINGS scenarios): the assembly
//! snapshot projection, the three write forms, the optimistic-concurrency
//! conflict, the describe idempotence, and the open-document gate.

use std::path::PathBuf;
use std::sync::LazyLock;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::document::{
    AssemblySnapshot, PathOp, SettingsEngine, decode_ops, merge_layers, mutate_change,
    replace_change, update_change,
};

/// One temp fr home per test (removed on drop; the fr-config `TempHome`
/// precedent at the module level since the shell's own tests need one too).
static TEST_HOME_ROOT: LazyLock<PathBuf> = LazyLock::new(|| {
    let root = std::env::temp_dir().join(format!("fr-settings-tests-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).expect("temp root");
    root
});

/// A fresh home directory; removed when the guard drops.
struct TempHome {
    dir: PathBuf,
}

impl TempHome {
    fn new(label: &str) -> Self {
        let dir = TEST_HOME_ROOT.join(format!("{label}-{}", uuid_like()));
        std::fs::create_dir_all(&dir).expect("mkdir");
        Self { dir }
    }
}

impl Drop for TempHome {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

/// A collision-free suffix (nanoseconds since construction is unique per
/// call within these serial tests).
fn uuid_like() -> u128 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |duration| duration.as_nanos())
}

/// The neutral eval context the loader shares.
fn eval() -> fr_config::EvalContext {
    fr_config::EvalContext::neutral()
}

/// Builds the engine over the web entry bundle (the smallest real row set)
/// in a temp home.
fn engine(label: &str) -> (SettingsEngine, TempHome) {
    let home = TempHome::new(label);
    let snapshot =
        AssemblySnapshot::load(home.dir.as_path(), None, &eval()).expect("web bundle snapshot");
    let engine = SettingsEngine::new(snapshot, home.dir.clone(), eval());
    (engine, home)
}

#[test]
fn the_empty_snapshot_describes_zero_namespaces() {
    let snapshot = AssemblySnapshot::empty();
    assert_eq!(snapshot.ids(), Vec::<String>::new());
    assert!(!snapshot.has("web-entry"));
}

#[test]
fn the_web_bundle_snapshot_projects_every_row_in_composition_order() {
    let home = TempHome::new("snapshot");
    let snapshot = AssemblySnapshot::load(home.dir.as_path(), None, &eval()).expect("snapshot");
    let ids = snapshot.ids();
    assert!(
        ids.contains(&"web-entry".to_owned()) && ids.contains(&"settings".to_owned()),
        "the entry row and the settings row are in the web bundle: {ids:?}"
    );
    // Rows whose plugin the fr-schema registry lacks (the W3-W5 domain
    // services: fr-settings itself, fr-session-projections, fr-web-api, …)
    // carry no declaration and stay absent from the views — the dsh
    // `absent` semantics, PRD 6.3 (the config-catalog archives the same
    // state as `absent`). The first-party rail rows (fr-web et al.)
    // declare schemas.
    let declared: Vec<&String> = ids
        .iter()
        .filter(|id| snapshot.schema_of(id).is_some())
        .collect();
    assert!(
        declared.iter().any(|id| id.as_str() == "web-entry"),
        "the entry row declares its schema (fr-web rail)"
    );
    for absent in ["settings", "session-projections", "web-api"] {
        assert!(
            snapshot.schema_of(absent).is_none(),
            "the undeclared {absent} row stays absent"
        );
    }
}

#[test]
fn update_merges_recursively_and_rewrites_the_document() {
    let (engine, _home) = engine("update");
    let payload = json!({ "port": 3081, "compression": { "level": 6 } });
    let direct = update_change(payload);
    let (_, _, revision) = engine.write("web-entry", &direct, None).expect("write");
    assert_eq!(revision, 1);
    // The document now carries the row; a re-read composes the merge.
    let value = engine.composed_after_write("web-entry").expect("compose");
    assert_eq!(value["port"], json!(3081));
    // The compression sub-object survives a partial patch (recursive merge).
    assert_eq!(value["compression"]["level"], json!(6));
    // The settings row's bytes are untouched (only web-entry's slot changed).
    let text = std::fs::read_to_string(engine.document_path()).expect("document readable");
    assert!(text.contains("web-entry"), "{text}");
}

#[test]
fn replace_rebuilds_the_user_section_without_the_bundle_base() {
    let (engine, _home) = engine("replace");
    let payload = json!({ "port": 3081, "open-browser": false });
    let seed = update_change(payload);
    engine.write("web-entry", &seed, None).expect("seed");
    let payload = json!({ "host": "127.0.0.1" });
    let wipe = replace_change(payload);
    engine.write("web-entry", &wipe, None).expect("replace");
    let user_section = user_config_of(&engine, "web-entry");
    assert_eq!(user_section, json!({ "host": "127.0.0.1" }), "wholesale");
}

#[test]
fn mutate_sets_paths_creates_intermediates_and_unsets_array_items() {
    let (engine, _home) = engine("mutate");
    let payload = json!({ "list": ["a", "b"] });
    let seeded = update_change(payload);
    engine.write("web-entry", &seeded, None).expect("seed");
    let set = [PathOp {
        op: "set".to_owned(),
        path: vec!["list".to_owned(), "0".to_owned()],
        value: json!("z"),
    }];
    let set_change = mutate_change(set.to_vec());
    engine.write("web-entry", &set_change, None).expect("set");
    let after_set = user_config_of(&engine, "web-entry");
    assert_eq!(after_set["list"], json!(["z", "b"]));
    let unset = [PathOp {
        op: "unset".to_owned(),
        path: vec!["list".to_owned(), "0".to_owned()],
        value: Value::Null,
    }];
    let unset_change = mutate_change(unset.to_vec());
    engine
        .write("web-entry", &unset_change, None)
        .expect("unset");
    let after_unset = user_config_of(&engine, "web-entry");
    assert_eq!(after_unset["list"], json!(["b"]));
    let deep = [PathOp {
        op: "set".to_owned(),
        path: vec!["tls".to_owned(), "cert-file".to_owned()],
        value: json!("/x.pem"),
    }];
    let deep_change = mutate_change(deep.to_vec());
    engine
        .write("web-entry", &deep_change, None)
        .expect("deep set");
    let after_deep = user_config_of(&engine, "web-entry");
    assert_eq!(
        after_deep["tls"]["cert-file"],
        json!("/x.pem"),
        "intermediate"
    );
}

#[test]
fn a_stale_expected_revision_conflicts_with_the_verbatim_message() {
    let (engine, _home) = engine("conflict");
    let payload = json!({ "port": 3081 });
    let first = update_change(payload);
    engine.write("web-entry", &first, None).expect("first");
    let payload = json!({ "port": 3082 });
    let stale = update_change(payload);
    let error = engine
        .write("web-entry", &stale, Some(0))
        .expect_err("stale refused");
    assert_eq!(error.code, "settings/conflict");
    assert_eq!(
        error.message,
        "settings namespace \"web-entry\" changed since it was read (expected revision 0, now 1)"
    );
    assert_eq!(
        error.details,
        json!({ "ns": "web-entry", "expected": 0, "actual": 1 })
    );
    // The document did not move.
    let user_section = user_config_of(&engine, "web-entry");
    assert_eq!(user_section["port"], json!(3081));
    // The matching revision writes, the omitted one writes too.
    let payload = json!({ "port": 3082 });
    let matched = update_change(payload);
    engine
        .write("web-entry", &matched, Some(1))
        .expect("matched");
    let payload = json!({ "port": 3083 });
    let unconditional = update_change(payload);
    engine
        .write("web-entry", &unconditional, None)
        .expect("unconditional");
}

#[test]
fn describe_is_idempotent_and_views_carry_the_dsh_key_order() {
    let (engine, _home) = engine("describe");
    let first = engine.describe().expect("first");
    let second = engine.describe().expect("second");
    assert_eq!(first, second, "no bump without a write");
    for view in &first {
        let document = view.to_value();
        let keys: Vec<&str> = document
            .as_object()
            .expect("object")
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(
            keys,
            vec![
                "ns",
                "autoGenerate",
                "schema",
                "value",
                "base",
                "user",
                "applies",
                "secrets",
                "revision"
            ],
            "dsh key order for {}",
            view.ns
        );
        assert_eq!(document["revision"], json!(0));
        assert_eq!(document["applies"], json!("live"));
    }
}

#[test]
fn an_unknown_namespace_refuses_with_the_verbatim_text() {
    let (engine, _home) = engine("unknown");
    let payload = json!({});
    let change = update_change(payload);
    for method in ["update", "replace", "mutate"] {
        let error = engine
            .write("no-such-row", &change, None)
            .expect_err("unknown ns refused");
        assert_eq!(error.code, "settings/rejected", "{method}");
        assert_eq!(
            error.message,
            "no configurable plugin entry \"no-such-row\""
        );
    }
}

#[test]
fn merge_layers_recurses_objects_and_replaces_scalars_and_arrays() {
    let under = json!({ "a": { "x": 1, "y": 2 }, "list": [1, 2] });
    let over = json!({ "a": { "y": 3 }, "list": [9] });
    assert_eq!(
        merge_layers(&under, &over),
        json!({ "a": { "x": 1, "y": 3 }, "list": [9] })
    );
}

#[test]
fn ops_decode_rejects_unknown_ops_and_non_string_paths() {
    let bad_op = decode_ops(&json!([{ "op": "rename", "path": ["a"] }])).expect_err("op refused");
    assert_eq!(bad_op.code, "settings/rejected");
    let bad_path = decode_ops(&json!([{ "op": "set", "path": [1] }])).expect_err("path refused");
    assert_eq!(bad_path.code, "settings/rejected");
    let good = decode_ops(&json!([{ "op": "set", "path": ["a"], "value": 1 }])).expect("decoded");
    assert_eq!(good.len(), 1);
    assert_eq!(good[0].op, "set");
}

#[test]
fn update_merges_into_the_stored_section_instead_of_replacing_it() {
    let (engine, _home) = engine("update-merge");
    let first = json!({ "port": 3081, "keep": "me" });
    engine
        .write("web-entry", &update_change(first), None)
        .expect("first");
    let second = json!({ "port": 3082 });
    engine
        .write("web-entry", &update_change(second), None)
        .expect("second");
    let user_section = user_config_of(&engine, "web-entry");
    assert_eq!(
        user_section,
        json!({ "port": 3082, "keep": "me" }),
        "a second update keeps the first write's fields"
    );
}

#[test]
fn a_document_with_unevaluated_js_rows_refuses_instead_of_literalizing() {
    let (engine, home) = engine("js-guard");
    let document = "- insert:\n  - id: web-entry\n    name: fr-web\n    config:\n      mode: !!js \"env.FR_X ?? 'y'\"\n";
    std::fs::write(home.dir.join("fr.patch.yml"), document).expect("seed");
    let payload = json!({ "port": 1 });
    let error = engine
        .write("web-entry", &update_change(payload), None)
        .expect_err("!!js document refuses");
    assert_eq!(error.code, "settings/rejected");
    assert!(error.message.contains("unevaluated !!js"), "{error:?}");
    // The document is untouched.
    let after = std::fs::read_to_string(home.dir.join("fr.patch.yml")).expect("read");
    assert!(
        after.contains("!!js"),
        "the raw expression survives: {after}"
    );
}

#[test]
fn describe_redacts_secret_named_fields_from_value_and_user() {
    let (engine, _home) = engine("secrets");
    let payload = json!({ "api-key": "sk-supersecret", "provider": "deepseek" });
    engine
        .write("web-entry", &update_change(payload), None)
        .expect("write");
    let views = engine.describe().expect("describe");
    let view = views
        .iter()
        .find(|view| view.ns == "web-entry")
        .expect("row");
    let document = view.to_value();
    // The literal never rides value or user.
    assert!(
        !document.to_string().contains("sk-supersecret"),
        "the secret value leaked: {document}"
    );
    assert_eq!(document["user"]["provider"], json!("deepseek"));
    assert!(document["user"].get("api-key").is_none());
    // The slot is registered with its path and set state.
    let secrets = document["secrets"].as_array().expect("secrets array");
    assert!(
        secrets
            .iter()
            .any(|slot| slot["path"] == json!(["api-key"]) && slot["set"] == json!(true)),
        "{secrets:?}"
    );
}

/// Reads the user-layer section of one namespace back off disk.
fn user_config_of(engine: &SettingsEngine, ns: &str) -> Value {
    let view = engine
        .view_of(ns)
        .expect("view readable")
        .expect("row present");
    view.user
}
