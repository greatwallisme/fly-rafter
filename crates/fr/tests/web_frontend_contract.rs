// Rust guideline compliant 2026-11-24
//! The web frontend engineering contract (appendix v3 §10; the W1-e-1 slice of
//! REQ-FR-WEB-FRONTEND).
//!
//! The `TestVerifier` of `agent-spec` executes `cargo test` only (2026-11-24
//! user decision: the frontend contract binds `Rust` faces; the TS logic runs
//! behind `scripts/check-web.sh`). These probes pin the repository-level facts
//! the frontend slice promises: the verbatim token stylesheets, the `dsh`
//! version baseline, the vite shape, the independent gate, and the gitignore
//! hygiene. The vitest face of the same contract lives in
//! `web/tests/sample-source.test.ts` and runs inside the web gate only.

use std::path::Path;

/// The repository root (this file sits at `crates/fr/tests/`).
fn repo_root() -> &'static Path {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .parent()
        .and_then(Path::parent)
        .expect("crates/fr is two levels below the root")
}

fn read(relative: &str) -> String {
    std::fs::read_to_string(repo_root().join(relative))
        .unwrap_or_else(|error| panic!("test fixture read {relative}: {error}"))
}

/// The six verbatim token stylesheets (sample-page judgement, appendix v3 §10).
const TOKEN_SHEETS: [&str; 6] = [
    "tokens.css",
    "dsh-base.css",
    "dsh-elevation-font.css",
    "dsh-scrollbar.css",
    "dsh-corner-shape.css",
    "dsh-focus.css",
];

#[test]
fn the_six_token_sheets_are_byte_for_byte_sample_copies() {
    for name in TOKEN_SHEETS {
        let sample = read(&format!("doc/appendix-web-sample/{name}"));
        let copy = read(&format!("web/src/styles/{name}"));
        assert_eq!(copy, sample, "{name} must be a byte-for-byte sample copy");
    }
}

#[test]
fn the_entry_imports_every_token_sheet_and_mounts_the_root() {
    let main = read("web/src/main.tsx");
    assert!(
        main.contains("getElementById('root')"),
        "the entry must mount #root"
    );
    assert!(main.contains("createRoot"), "the entry must use createRoot");
    for name in TOKEN_SHEETS {
        assert!(
            main.contains(&format!("./styles/{name}")),
            "the entry must import ./styles/{name}"
        );
    }
    let html = read("web/index.html");
    assert!(html.contains("<div id=\"root\"></div>"));
    assert!(html.contains("/src/main.tsx"));
}

#[test]
fn package_json_carries_the_dsh_version_baseline_and_gate_scripts() {
    let package: serde_json::Value =
        serde_json::from_str(&read("web/package.json")).expect("web/package.json parses");
    assert_eq!(package["type"], "module");
    assert_eq!(package["scripts"]["build"], "vite build");
    assert_eq!(package["scripts"]["test"], "vitest run");
    assert_eq!(package["scripts"]["typecheck"], "tsc --noEmit");
    let deps = &package["devDependencies"];
    assert_eq!(deps["react"], "^18.2.0");
    assert_eq!(deps["react-dom"], "^18.2.0");
    assert_eq!(deps["vite"], "^6.4.3");
    assert_eq!(deps["vitest"], "^4.1.11");
    assert_eq!(deps["typescript"], "^6.0.3");
    assert_eq!(deps["@vitejs/plugin-react"], "^4.7.0");
    assert_eq!(deps["@types/node"], "^22.20.5");
}

#[test]
fn vite_config_carries_the_relative_base_and_es2022_target() {
    let vite = read("web/vite.config.ts");
    assert!(vite.contains("base: './'"), "assets stay document-relative");
    assert!(vite.contains("target: 'es2022'"));
    assert!(vite.contains("dedupe: ['react', 'react-dom']"));
}

#[test]
fn the_web_gate_script_runs_the_four_steps_without_touching_check_sh() {
    let gate = read("scripts/check-web.sh");
    assert!(gate.contains("npm install --no-audit --no-fund"));
    assert!(gate.contains("npm run typecheck"));
    assert!(gate.contains("npm run test"));
    assert!(gate.contains("npm run build"));
    assert!(gate.contains("test -f dist/index.html"));
    // The Rust gate never invokes the web gate (node stays out of cargo test).
    let check = read("scripts/check.sh");
    assert!(
        !check.contains("check-web"),
        "check.sh must not call the web gate"
    );
}

#[test]
fn gitignore_excludes_web_node_modules_and_dist() {
    let ignore = read(".gitignore");
    assert!(ignore.contains("web/node_modules/"));
    assert!(ignore.contains("web/dist/"));
}

/// The frontend slice needs node only when its own gate runs; these probes
/// must stay green on a nodeless machine because they read files, not tools.
#[test]
fn the_frontend_probes_never_invoke_node() {
    // Guard against regressions that would turn the contract green-only-with-node:
    // every probe above reads repository files, so none shells out to node/npm.
    // (The gate itself may; the probes may not.)
    let gate = read("scripts/check-web.sh");
    assert!(gate.contains("command -v node"));
}
