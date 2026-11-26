// Rust guideline compliant 2026-11-24
//! The web frontend engineering contract (appendix v3 §10; the W1-e-1 slice of
//! REQ-FR-WEB-FRONTEND).
//!
//! The `TestVerifier` of `agent-spec` executes `cargo test` only (2026-11-24
//! user decision: the frontend contract binds `Rust` faces; the TS logic runs
//! behind `scripts/check-web.sh`). These probes pin the repository-level facts
//! the frontend slice promises: the verbatim stylesheets, the `dsh` version
//! baseline, the vite shape, the independent gate, and the gitignore hygiene.
//! The vitest face of the same contract lives in
//! `web/tests/sample-source.test.ts` and pins the SAME fact set (2026-11-24
//! code-review verdict: the two faces assert one contract).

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
        .unwrap_or_else(|error| format!("<unreadable {relative}: {error}>"))
}

/// The stylesheets copied verbatim from the sample page (appendix v3 §10):
/// six token sheets, the shell `theme.css`, and the ten component sheets the
/// sample `index.html` links (W5-e-0a: the shell/base sheets the earlier
/// slices left out, so the built page carries real geometry).
const SAMPLE_SHEETS: [&str; 17] = [
    "tokens.css",
    "dsh-base.css",
    "dsh-elevation-font.css",
    "dsh-scrollbar.css",
    "dsh-corner-shape.css",
    "dsh-focus.css",
    "theme.css",
    "layout.css",
    "sidebar.css",
    "conversation.css",
    "chat.css",
    "composer.css",
    "tool.css",
    "blocks.css",
    "logview.css",
    "modals.css",
    "roster.css",
];

/// The sample `index.html` link order, which resolves the six cross-sheet
/// selector collisions (`body`, `.headerActions`, `.fileCard`, `.titleRow`,
/// `from`, `to`) — a re-order silently changes which rule wins.
const SAMPLE_LINK_ORDER: [&str; 12] = [
    "tokens.css",
    "theme.css",
    "layout.css",
    "sidebar.css",
    "conversation.css",
    "chat.css",
    "composer.css",
    "tool.css",
    "blocks.css",
    "logview.css",
    "modals.css",
    "roster.css",
];

/// The spec-pinned devDependency baseline (REQ-FR-WEB-FRONTEND-1, verbatim
/// from the dsh `apps/web` checkout plus the React 18 type pairing).
const PINNED_DEPS: [(&str, &str); 9] = [
    ("@types/node", "^22.20.5"),
    ("@types/react", "^18.3.12"),
    ("@types/react-dom", "^18.3.1"),
    ("@vitejs/plugin-react", "^4.7.0"),
    ("react", "^18.2.0"),
    ("react-dom", "^18.2.0"),
    ("typescript", "^6.0.3"),
    ("vite", "^6.4.3"),
    ("vitest", "^4.1.11"),
];

/// Command names whose presence in `scripts/check.sh` would give the Rust
/// four-gate a node dependency (the 2026-11-24 user decision forbids all of
/// them, not just one spelling).
const NODE_COMMANDS: [&str; 4] = ["npm", "npx", "node ", "pnpm"];

#[test]
fn every_copied_stylesheet_is_a_byte_for_byte_sample_copy() {
    for name in SAMPLE_SHEETS {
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
    for name in SAMPLE_SHEETS {
        assert!(
            main.contains(&format!("./styles/{name}")),
            "the entry must import ./styles/{name}"
        );
    }
    let html = read("web/index.html");
    assert!(html.contains("<div id=\"root\"></div>"));
    assert!(html.contains("/src/main.tsx"));
}

/// The sample `index.html` link order is load-bearing: six selectors are
/// declared in two sheets with different bodies, and CSS resolves them by
/// source order. The entry must therefore import the twelve sample sheets in
/// exactly the sample's order, and the three slice-transcribed sheets must
/// come after them so their roster-derived rules win deterministically.
#[test]
fn the_entry_preserves_the_sample_stylesheet_order() {
    let main = read("web/src/main.tsx");
    let imported: Vec<&str> = main
        .lines()
        .filter_map(|line| line.trim().strip_prefix("import './styles/"))
        .filter_map(|rest| rest.strip_suffix('\''))
        .collect();
    let order_of = |name: &str| imported.iter().position(|candidate| *candidate == name);
    for name in SAMPLE_LINK_ORDER {
        assert!(
            order_of(name).is_some(),
            "the entry must import ./styles/{name}"
        );
    }
    let positions: Vec<usize> = SAMPLE_LINK_ORDER
        .iter()
        .filter_map(|name| order_of(name))
        .collect();
    assert_eq!(positions.len(), SAMPLE_LINK_ORDER.len());
    assert!(
        positions.windows(2).all(|pair| pair[0] < pair[1]),
        "the twelve sample sheets must keep the sample index.html link order \
         (six selectors are declared twice and resolve by source order)"
    );
    // The three slice-transcribed sheets come last so their roster-derived
    // rules win over the sample sheet that declares the same selectors.
    let last_sample = order_of("roster.css").unwrap_or_default();
    for name in ["plan-goal.css", "schedule.css", "terminal-jobs.css"] {
        assert!(
            order_of(name).is_some_and(|at| at > last_sample),
            "{name} must follow the sample sheets so its rules win"
        );
    }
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
    for (name, version) in PINNED_DEPS {
        assert_eq!(
            deps[name], version,
            "devDependency {name} must stay at the pinned dsh baseline {version}"
        );
    }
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
    assert!(gate.contains("npm ci --no-audit --no-fund"));
    assert!(gate.contains("npm run typecheck"));
    assert!(gate.contains("npm run test"));
    assert!(gate.contains("npm run build"));
    assert!(gate.contains("rm -rf dist"));
    assert!(gate.contains("test -f dist/index.html"));
    // The Rust gate never invokes node/npm (node stays out of cargo test).
    let check = read("scripts/check.sh");
    for command in NODE_COMMANDS {
        assert!(
            !check.contains(command),
            "check.sh must not invoke {command}: the Rust four-gate stays nodeless"
        );
    }
}

#[test]
fn gitignore_excludes_web_node_modules_and_dist() {
    let ignore = read(".gitignore");
    assert!(ignore.contains("web/node_modules/"));
    assert!(ignore.contains("web/dist/"));
}

/// This probe file is the contract face `agent-spec` binds; if a later edit
/// gives any probe a node dependency, the documented nodeless-green guarantee
/// dies. Pin the guarantee structurally: no process-spawning import may
/// appear. The needles are assembled at runtime so this source never carries
/// them verbatim (a self-inspection check that matched its own text would be
/// vacuous).
#[test]
fn the_contract_probes_never_shell_out() {
    let probes = read("crates/fr/tests/web_frontend_contract.rs");
    let command = format!("{}{}", "process", "::Command");
    let module = format!("{}{}", "std", "::process");
    for shape in [command.as_str(), module.as_str()] {
        assert!(
            !probes.contains(shape),
            "this probe file must stay read-only: it would depend on host tools"
        );
    }
    let gate = read("scripts/check-web.sh");
    assert!(
        gate.contains("command -v node"),
        "the gate keeps its explicit node prerequisite check"
    );
}
