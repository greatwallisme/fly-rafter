use super::lookup;
use crate::schema::{to_json_schema, validate};

/// The `bash-local` nested group pins the dsh `dsh-bash-local`
/// package defaults (PRD 6.4's 120000/600000/64000 layer).
#[test]
fn shell_config_pins_the_bash_local_group() {
    let schema = lookup("fr-shell").expect("the fr-shell declaration");
    let projected = to_json_schema(schema);
    let group = projected
        .pointer("/anyOf/0/properties/bash-local/anyOf/0/properties")
        .cloned()
        .unwrap_or_else(|| panic!("the bash-local group projects: {projected}"));
    for (key, expected) in [
        ("timeout-ms", serde_json::json!(120_000.0)),
        ("max-timeout-ms", serde_json::json!(600_000.0)),
        ("max-output-bytes", serde_json::json!(64_000.0)),
    ] {
        assert_eq!(
            group.get(key).and_then(|row| row.get("default")),
            Some(&expected),
            "{key}"
        );
    }
    let ok = serde_json::json!({
        "bash-local": {
            "cwd": "/repo",
            "timeout-ms": 60_000,
            "max-timeout-ms": 600_000,
            "max-output-bytes": 64_000,
        }
    });
    assert!(
        validate(schema, &ok).is_empty(),
        "the group config validates"
    );
    let bad = serde_json::json!({"bash-local": {"cwd": 7}});
    assert!(
        !validate(schema, &bad).is_empty(),
        "a non-string cwd refuses"
    );
    let foreign = serde_json::json!({"bash-local": {"unknown": 1}});
    assert!(
        !validate(schema, &foreign).is_empty(),
        "the nested group stays closed"
    );
}
