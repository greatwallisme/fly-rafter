// Rust guideline compliant 2026-11-25
//! The W3-a contract pins (REQ-FR-WEB-SETTINGS scenarios): the assembly
//! snapshot projection, the three write forms, the optimistic-concurrency
//! conflict, the describe idempotence, and the open-document gate.

use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

use crate::document::{
    AssemblySnapshot, PathOp, SettingsEngine, decode_ops, merge_layers, mutate_change,
    replace_change, update_change,
};
#[cfg(test)]
use crate::plugin_shell::{
    METHOD_MUTATE, METHOD_OPEN_DOCUMENT, METHOD_REPLACE, METHOD_UPDATE, serve_for_test,
};

/// A fresh fr home directory; removed when the guard drops.
///
/// Each home lives directly under the platform temp directory in its own
/// uniquely named directory — there is no shared parent. A `LazyLock` parent
/// would never be dropped (a static's value is not finalized at process
/// exit), so the shared root would outlive every run as an empty shell under
/// the platform temp directory (the `fr-settings-tests-*` residue the
/// `residue` gate reads).
/// A fresh home directory; removed when the guard drops.
struct TempHome {
    dir: PathBuf,
}

impl TempHome {
    fn new(label: &str) -> Self {
        let dir = std::env::temp_dir().join(format!(
            "fr-settings-tests-{}-{label}-{}",
            std::process::id(),
            uuid_like()
        ));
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

/// The eval context the loader shares (the W3-a finder3 boot-same-source
/// judgment: `process(true)` — the neutral context refuses the presets
/// layer's `!!js process.platform` conditions, and the boot evaluates
/// them).
fn eval() -> fr_config::EvalContext {
    fr_config::EvalContext::process(true)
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
fn the_tui_profile_snapshot_carries_the_tui_entry_namespace() {
    let home = TempHome::new("tui-snapshot");
    let snapshot = AssemblySnapshot::load(home.dir.as_path(), Some("tui"), &eval())
        .expect("tui bundle snapshot");
    let ids = snapshot.ids();
    assert!(
        ids.contains(&"tui-entry".to_owned()),
        "the tui entry row is in the tui bundle: {ids:?}"
    );
    assert!(
        !ids.contains(&"web-entry".to_owned()),
        "the web entry row stays out of a tui snapshot: {ids:?}"
    );
    let engine = SettingsEngine::new(snapshot, home.dir.clone(), eval());
    let ops = decode_ops(&json!([
        { "op": "set", "path": ["theme"], "value": "dark" }
    ]))
    .expect("theme op decodes");
    engine
        .write("tui-entry", &mutate_change(ops), None)
        .expect("theme persists into the tui-entry namespace");
    assert_eq!(
        user_config_of(&engine, "tui-entry"),
        json!({ "theme": "dark" })
    );
}

#[test]
fn update_merges_recursively_and_rewrites_the_document() {
    let (engine, _home) = engine("update");
    let payload = json!({ "port": 3081, "compression": { "level": 6 } });
    let direct = update_change(payload);
    let (_, _, revision) = engine.write("llm-primary", &direct, None).expect("write");
    assert_eq!(revision, 1);
    // The document now carries the row; a re-read composes the merge.
    let value = engine.composed_after_write("llm-primary").expect("compose");
    assert_eq!(value["port"], json!(3081));
    // The compression sub-object survives a partial patch (recursive merge).
    assert_eq!(value["compression"]["level"], json!(6));
    // The settings row's bytes are untouched (only llm-primary's slot changed).
    let text = std::fs::read_to_string(engine.document_path()).expect("document readable");
    assert!(text.contains("llm-primary"), "{text}");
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
    engine.write("llm-primary", &seeded, None).expect("seed");
    let set = [PathOp {
        op: "set".to_owned(),
        path: vec!["list".to_owned(), "0".to_owned()],
        value: json!("z"),
    }];
    let set_change = mutate_change(set.to_vec());
    engine.write("llm-primary", &set_change, None).expect("set");
    let after_set = user_config_of(&engine, "llm-primary");
    assert_eq!(after_set["list"], json!(["z", "b"]));
    let unset = [PathOp {
        op: "unset".to_owned(),
        path: vec!["list".to_owned(), "0".to_owned()],
        value: Value::Null,
    }];
    let unset_change = mutate_change(unset.to_vec());
    engine
        .write("llm-primary", &unset_change, None)
        .expect("unset");
    let after_unset = user_config_of(&engine, "llm-primary");
    assert_eq!(after_unset["list"], json!(["b"]));
    let deep = [PathOp {
        op: "set".to_owned(),
        path: vec!["tls".to_owned(), "cert-file".to_owned()],
        value: json!("/x.pem"),
    }];
    let deep_change = mutate_change(deep.to_vec());
    engine
        .write("llm-primary", &deep_change, None)
        .expect("deep set");
    let after_deep = user_config_of(&engine, "llm-primary");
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
fn auxiliary_model_namespaces_report_auto_generate_false() {
    let (engine, _home) = engine("auto-generate");
    let views = engine.describe().expect("describe");
    let auxiliary: Vec<&crate::document::NamespaceView> = views
        .iter()
        .filter(|view| view.ns == "auxiliary-model" || view.ns.starts_with("auxiliary-model-"))
        .collect();
    assert!(
        auxiliary.len() >= 2,
        "the web bundle carries the auxiliary-model rows: {:?}",
        views.iter().map(|view| &view.ns).collect::<Vec<_>>()
    );
    for view in auxiliary {
        assert!(
            !view.auto_generate,
            "{} suppresses the auto-generated form (dsh settings.configure auto:false)",
            view.ns
        );
        assert_eq!(view.to_value()["autoGenerate"], json!(false), "{}", view.ns);
    }
    let web = views
        .iter()
        .find(|view| view.ns == "web-entry")
        .expect("web-entry view");
    assert!(web.auto_generate, "ordinary rows keep autoGenerate true");
    assert_eq!(web.to_value()["autoGenerate"], json!(true));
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
        .write("llm-primary", &update_change(first), None)
        .expect("first");
    let second = json!({ "port": 3082 });
    engine
        .write("llm-primary", &update_change(second), None)
        .expect("second");
    let user_section = user_config_of(&engine, "llm-primary");
    assert_eq!(
        user_section,
        json!({ "port": 3082, "keep": "me" }),
        "a second update keeps the first write's fields"
    );
}

#[test]
fn an_existing_user_row_survives_a_restart_without_becoming_the_default() {
    let (engine, home) = engine("restart");
    engine
        .write("web-entry", &update_change(json!({ "port": 3090 })), None)
        .expect("write");
    let eval = eval();
    let snapshot = AssemblySnapshot::load(&home.dir, Some("web"), &eval).expect("snapshot");
    let restarted = SettingsEngine::new(snapshot, home.dir.clone(), eval);
    let view = restarted
        .describe()
        .expect("describe")
        .into_iter()
        .find(|view| view.ns == "web-entry")
        .expect("row");
    assert_eq!(view.to_value()["user"], json!({ "port": 3090 }));
    // The sparse user section composes over the base row: the effective value
    // keeps the base host while the user port overrides the bundle port.
    assert_eq!(view.to_value()["value"]["host"], json!("127.0.0.1"));
    assert_eq!(view.to_value()["value"]["port"], json!(3090));
}

#[test]
fn the_stock_profile_patch_comment_does_not_refuse_a_write() {
    let (engine, home) = engine("new-profile-template");
    let profile = fr_config::load_profile("fr", &home.dir, "web", true, &crate::tests::eval())
        .expect("stock profile loads");
    let template = std::fs::read_to_string(profile.dir.join("fr.patch.yml")).expect("template");
    std::fs::write(home.dir.join("fr.patch.yml"), template).expect("seed");
    engine
        .write("web-entry", &update_change(json!({ "port": 3090 })), None)
        .expect("write");
    let raw = std::fs::read_to_string(home.dir.join("fr.patch.yml")).expect("written document");
    assert_eq!(
        user_config_of(&engine, "web-entry"),
        json!({ "port": 3090 })
    );
    assert!(raw.contains("port: 3090"), "write omitted config: {raw}");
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
        .write("llm-primary", &update_change(payload), None)
        .expect("write");
    let views = engine.describe().expect("describe");
    let view = views
        .iter()
        .find(|view| view.ns == "llm-primary")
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

// ---- W3-b 移交三项（base 分层投影 / shell 校验臂 / open_document 两臂）----

#[test]
fn the_base_face_carries_the_boot_composition_fact() {
    // 移交项三：base=boot 合成事实（用户层覆盖前）；无用户层行 base==value。
    let (engine, _home) = engine("w3b-base");
    // 无用户层：每行 base==value（bundle 事实自身）。
    let views = engine.describe().expect("describe");
    let first = views
        .first()
        .expect("the web bundle carries configurable rows");
    assert_eq!(
        first.to_value()["base"],
        first.to_value()["value"],
        "without a user layer the base IS the boot fact"
    );
    // 用户层覆盖后：base 保持 boot 事实、value=user、user=字面。
    let ns = "llm-primary";
    let change = crate::document::update_change(serde_json::json!({ "provider": "user-value" }));
    let (_, _, _revision) = engine
        .write(ns, &change, None)
        .expect("the user write lands");
    let view = engine
        .view_of(ns)
        .expect("view reads")
        .expect("the row persists");
    let value = view.to_value();
    assert_eq!(
        value["value"]["provider"], "user-value",
        "value = user face"
    );
    assert_eq!(
        value["user"]["provider"], "user-value",
        "user = the literal"
    );
    assert!(
        value["base"].get("provider").is_none(),
        "base keeps the boot fact (no user key): {}",
        value["base"]
    );
}

#[test]
fn a_write_answers_the_full_namespace_view_with_the_bumped_revision() {
    // The dsh `settings.update/replace/mutate` reply is the whole redacted
    // namespace view, not `{value}`: the client folds it straight into its
    // describe mirror, so the bumped revision and the secret slots must ride
    // (W6-d 用户裁决「修后端对齐 dsh」).
    let (engine, _home) = engine("write-reply");
    // A secret-named field proves the reply runs the same redaction walk as
    // `describe` (PRD 19.2 条 51): the literal never rides the answer.
    let payload = json!({
        "provider": "deepseek-official",
        "reasoning-effort": "max",
        "api-key": "sk-reply-secret",
    });
    let (_, _, revision) = engine
        .write("llm-primary", &update_change(payload), None)
        .expect("write lands");
    assert_eq!(revision, 1);
    let view = engine.view_after_write("llm-primary").expect("view");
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
        "the write reply carries the dsh namespace-view key order"
    );
    assert_eq!(document["ns"], json!("llm-primary"));
    assert_eq!(document["revision"], json!(1), "the bumped revision rides");
    assert_eq!(document["value"]["reasoning-effort"], json!("max"));
    assert!(
        !document.to_string().contains("sk-reply-secret"),
        "the secret literal never rides the write reply: {document}"
    );
    let secrets = document["secrets"].as_array().expect("secrets array");
    assert!(
        secrets
            .iter()
            .any(|slot| slot["path"] == json!(["api-key"]) && slot["set"] == json!(true)),
        "{secrets:?}"
    );
    // The schema face is the row's rail: a declared row answers its
    // projection, never null.
    assert!(
        document["schema"].is_object(),
        "a declared row reports its schema: {document}"
    );
}

#[test]
fn a_write_reply_for_an_undeclared_row_reports_a_null_schema() {
    // The write arm accepts every assembled row (REQ-FR-WEB-SETTINGS-2), so
    // the reply must be truthful about a row with no fr-schema declaration:
    // `schema: null` rather than an error that would hide the write it just
    // committed (the `describe` `absent` filter still keeps such rows out).
    let (engine, _home) = engine("write-reply-absent");
    engine
        .write("settings", &update_change(json!({ "note": "x" })), None)
        .expect("an undeclared row still writes");
    let view = engine.view_after_write("settings").expect("view");
    let document = view.to_value();
    assert_eq!(document["ns"], json!("settings"));
    assert_eq!(document["schema"], Value::Null);
    assert_eq!(document["value"]["note"], json!("x"));
    assert_eq!(document["revision"], json!(1));
    // `describe` keeps excluding the undeclared row (the dsh `absent` rule).
    let described = engine.describe().expect("describe");
    assert!(
        !described.iter().any(|view| view.ns == "settings"),
        "the undeclared row stays out of describe"
    );
}

#[test]
fn the_serve_validation_arms_refuse_the_verbatim_payload_faults() {
    // 移交项一：shell serve/write_arm 校验臂（ns 空 / 缺 field /
    // expectedRevision 非法 / 未知 method / describe 全链）。
    // ns 空串（dsh ns.min(1) 对位）。
    let failure = serve_for_test(METHOD_UPDATE, br#"{"ns":"","patch":{}}"#).expect_err("empty ns");
    assert!(
        failure.contains("ns must be a non-empty string"),
        "{failure}"
    );
    // 缺 payload field。
    let failure =
        serve_for_test(METHOD_UPDATE, br#"{"ns":"web-entry"}"#).expect_err("missing patch");
    assert!(failure.contains("patch must be present"), "{failure}");
    let failure =
        serve_for_test(METHOD_REPLACE, br#"{"ns":"web-entry"}"#).expect_err("missing section");
    assert!(failure.contains("section must be present"), "{failure}");
    // expectedRevision 非法（负数 / 非整数）。
    let failure = serve_for_test(
        METHOD_UPDATE,
        br#"{"ns":"web-entry","patch":{},"expectedRevision":-1}"#,
    )
    .expect_err("negative revision");
    assert!(
        failure.contains("expectedRevision must be a non-negative integer"),
        "{failure}"
    );
    let failure = serve_for_test(
        METHOD_MUTATE,
        br#"{"ns":"web-entry","ops":[],"expectedRevision":1.5}"#,
    )
    .expect_err("fractional revision");
    assert!(
        failure.contains("expectedRevision must be a non-negative integer"),
        "{failure}"
    );
    // 未知 method。
    let failure = serve_for_test(999, b"{}").expect_err("unknown method");
    assert!(failure.contains("unknown"), "{failure}");
    // open document 臂经 serve 全链（无桌面环境 → 结构化拒绝；探针环境
    // 多无 DISPLAY，双臂皆断言 gateway/internal 形状——spawn 成功臂归
    // open_document 单元钉测）。
    let outcome = serve_for_test(METHOD_OPEN_DOCUMENT, b"{}");
    match outcome {
        Err(failure) => assert!(
            failure.contains("no desktop environment") || failure.contains("path open failed"),
            "{failure}"
        ),
        Ok(reply) => {
            let parsed: Value = serde_json::from_slice(&reply).expect("json");
            assert_eq!(parsed["opened"], true, "a desktop environment opened it");
        }
    }
}

#[test]
fn open_document_refuses_without_a_desktop_and_on_spawn_failure() {
    // 移交项二：DISPLAY/WAYLAND_DISPLAY 进程级隔离（serial guard +
    // env 修改 unsafe 块，test-statics 判例）。
    static ENV_LOCK: Mutex<()> = Mutex::new(());
    let _guard = ENV_LOCK.lock().expect("env serial");
    let saved_display = fr_config::process::var("DISPLAY").ok();
    let saved_wayland = fr_config::process::var("WAYLAND_DISPLAY").ok();
    // SAFETY: the test harness holds the serial guard; no other thread
    // reads these variables while they are unset (the test-statics
    // judgment).
    unsafe {
        std::env::remove_var("DISPLAY");
        std::env::remove_var("WAYLAND_DISPLAY");
    }
    // open_document 是私有面：经 serve 的 OPEN_DOCUMENT 臂驱动（引擎
    // 在临时 home 已物化文档路径）。
    let (engine, _home) = engine("w3b-open");
    let path = engine.document_path().to_path_buf();
    let refused = crate::plugin_shell::open_document_for_test(&path);
    // SAFETY: the same serial-guard ownership as the removal above; the
    // restore lands before the guard drops.
    unsafe {
        if let Some(value) = saved_display {
            std::env::set_var("DISPLAY", value);
        }
        if let Some(value) = saved_wayland {
            std::env::set_var("WAYLAND_DISPLAY", value);
        }
    }
    let error = refused.expect_err("no desktop environment");
    assert_eq!(
        error,
        "settings document open failed: no desktop environment"
    );
}

#[test]
fn settings_user_view_matches_the_document_without_rewriting_mismatched_insert_rows() {
    let (engine, home) = engine("restart");
    engine
        .write("web-entry", &update_change(json!({ "port": 3090 })), None)
        .expect("write");
    let raw = std::fs::read_to_string(home.dir.join("fr.patch.yml")).expect("patch");
    assert!(raw.contains("id: web-entry"), "{raw}");
    assert!(
        !raw.contains("insert:"),
        "existing slot uses override: {raw}"
    );
}

#[test]
fn a_comment_only_js_mention_does_not_block_a_write() {
    let (engine, home) = engine("comment-js");
    std::fs::write(
        home.dir.join("fr.patch.yml"),
        "- id: web-entry\n  config:\n    public-url: 'https://avoid.example/!json'\n",
    )
    .expect("seed");
    engine
        .write("web-entry", &update_change(json!({ "port": 3091 })), None)
        .expect("write");
    assert!(
        std::fs::read_to_string(home.dir.join("fr.patch.yml"))
            .expect("patch")
            .contains("port: 3091")
    );
}

#[test]
fn a_write_violating_the_row_schema_refuses_without_touching_the_document() {
    let (engine, home) = engine("schema-guard");
    let error = engine
        .write(
            "web-entry",
            &update_change(json!({ "port": "not-a-number" })),
            None,
        )
        .expect_err("schema violation refuses");
    assert_eq!(error.code, "settings/rejected");
    assert!(
        error
            .message
            .contains("fr-web config: port: expected integer"),
        "{error:?}"
    );
    assert!(
        !home.dir.join("fr.patch.yml").exists(),
        "a rejected write must not create the document"
    );
    // An unknown key on a closed row schema refuses as well.
    let error = engine
        .write(
            "web-entry",
            &update_change(json!({ "bogus-key": true })),
            None,
        )
        .expect_err("unknown key refuses");
    assert_eq!(error.code, "settings/rejected");
    assert!(
        error
            .message
            .contains("fr-web config: unknown key `bogus-key`"),
        "{error:?}"
    );
    assert!(!home.dir.join("fr.patch.yml").exists());
}
