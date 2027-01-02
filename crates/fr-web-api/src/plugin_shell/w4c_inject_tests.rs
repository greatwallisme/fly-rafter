use super::*;

/// The W4-c inject rows: the terminal adapter forwards the browser
/// band and the observation band; the environment/create cwd chain
/// reads the working-directory face (the undeclared gate refuses an
/// un-injected require — the real-boot probe caught the missing
/// schedule row in W4-b).
#[test]
fn the_descriptor_pins_the_static_inject_set() {
    let value: Value = serde_json::from_slice(&descriptor_bytes()).expect("descriptor is JSON");
    let inject = value["inject"].as_array().expect("inject rows");
    for row in ["jobs", "terminals", "working-directory"] {
        assert!(
            inject.contains(&serde_json::json!(row)),
            "the static inject set carries {row}: {inject:?}"
        );
    }
    // The domain constants stay the injected service names (an
    // equality pin: the adapter requires exactly these faces).
    assert_eq!(fr_wire::services::jobs::SERVICE_NAME, "jobs");
    assert_eq!(
        fr_wire::services::terminals_browser::SERVICE_NAME,
        "terminals"
    );
    assert_eq!(
        fr_wire::services::working_directory::SERVICE_NAME,
        "working-directory"
    );
}
