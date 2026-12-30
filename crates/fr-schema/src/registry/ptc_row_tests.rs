use super::lookup;
use crate::schema::Schema;

/// The rail pins the dsh `NodeConfig` defaults (config.ts lines
/// 31-44) and refuses foreign keys.
#[test]
fn ptc_config_pins_the_dsh_runtime_defaults() {
    let schema = lookup("fr-ptc").expect("the ptc declaration");
    let Schema::Object {
        properties,
        additional_properties,
        ..
    } = schema
    else {
        panic!("the ptc declaration is an object");
    };
    assert!(!additional_properties, "the rail object is closed");
    let names: Vec<_> = properties
        .iter()
        .map(|property| property.name.as_str())
        .collect();
    assert_eq!(
        names,
        vec![
            "disable-node-api",
            "timeout-ms",
            "max-timeout-ms",
            "max-output-bytes",
            "max-old-generation-size-mb",
            "max-message-bytes",
            "max-pending-calls",
            "stop-grace-ms",
            "grace-ms",
            "launch",
            "max-sub-calls-per-minute",
            "max-parallel-sub-calls",
            "execution-mode",
            "script-persistence",
            "repl-scoped",
        ]
    );
    let default_of = |name: &str| {
        properties
            .iter()
            .find(|property| property.name == name)
            .and_then(|property| match &property.schema {
                Schema::Integer { default, .. } => *default,
                _ => None,
            })
    };
    assert_eq!(default_of("timeout-ms"), Some(120_000));
    assert_eq!(default_of("max-timeout-ms"), Some(600_000));
    assert_eq!(default_of("max-output-bytes"), Some(67_108_864));
    assert_eq!(default_of("max-old-generation-size-mb"), Some(512));
    assert_eq!(default_of("max-message-bytes"), Some(134_217_728));
    assert_eq!(default_of("max-pending-calls"), Some(128));
    assert_eq!(default_of("stop-grace-ms"), Some(3_000));
    assert_eq!(default_of("grace-ms"), Some(3_000));
    assert_eq!(default_of("max-sub-calls-per-minute"), Some(1_024));
    assert_eq!(default_of("max-parallel-sub-calls"), Some(10));
    let mode = properties
        .iter()
        .find(|property| property.name == "execution-mode")
        .map(|property| &property.schema);
    let Some(Schema::String {
        candidates,
        default,
        ..
    }) = mode
    else {
        panic!("the execution-mode property is a string enum");
    };
    assert_eq!(candidates, &vec!["persistent-in-memory".to_owned()]);
    assert_eq!(default.as_deref(), Some("persistent-in-memory"));
}
