// Rust guideline compliant 2026-11-07
//! The embedded child runtime source assembly (Phase 21 decision D4).
//!
//! The child assets are plain JavaScript hand ports of the dsh
//! `ptc-runtime-node` sources (see `js/*.js` port headers) and ship
//! inside this crate via `include_str!`; the host starts the child with
//! `--input-type=module --eval <assembled source>` (the dsh
//! `scriptBootstrapArgs` source-mode precedent), so no bootstrap file
//! has to exist inside a confined execution world.
//!
//! Two bundles share one vocabulary base: the per-call evaluator and
//! the persistent REPL. Each bundle is the header imports, the shared
//! assets in dependency order, the entry asset, and one generated
//! entry line carrying the validated frame limit — the dsh source
//! glue inlines `maxMessageBytes` the same way (dsh `launch.ts` line
//! 73).

use crate::config::{LaunchConfig, LaunchKind};

/// The shared assets in concatenation order (dependency order: every
/// file's runtime calls resolve through `Ptc` lookups that preceding
/// files have already populated).
const SHARED_ASSETS: [&str; 8] = [
    include_str!("../js/environment.js"),
    include_str!("../js/output-json.js"),
    include_str!("../js/json-wire.js"),
    include_str!("../js/scoped-repl.js"),
    include_str!("../js/channel.js"),
    include_str!("../js/bootstrap.js"),
    include_str!("../js/scoped-main.js"),
    include_str!("../js/control.js"),
];

/// The per-call evaluator asset.
const PROCESS_ASSET: &str = include_str!("../js/process.js");

/// The persistent REPL asset.
const PERSISTENT_ASSET: &str = include_str!("../js/persistent-process.js");

/// The per-call bundle header: every external name the shared assets
/// and the process entry reference.
const PROCESS_HEADER: &str =
    "import { inspect } from 'node:util'\nimport { Socket } from 'node:net'\n";

/// The persistent bundle header: the REPL entry additionally uses the
/// async-hooks, repl, and stream modules (the same binding names the
/// dsh module imports provide).
const PERSISTENT_HEADER: &str = concat!(
    "import { inspect } from 'node:util'\n",
    "import { AsyncLocalStorage } from 'node:async_hooks'\n",
    "import { start } from 'node:repl'\n",
    "import { PassThrough, Writable } from 'node:stream'\n",
    "import { Socket } from 'node:net'\n",
);

/// Assembles one eval source: header, shared assets, entry asset, and
/// the generated entry line with the frame limit inlined (the child
/// revalidates the number, the dsh `runNodeMain` guard).
fn assemble(header: &str, entry_asset: &str, entry_line: &str, max_message_bytes: u32) -> String {
    let mut source = String::with_capacity(
        header.len() + entry_asset.len() + entry_line.len() + 64 * SHARED_ASSETS.len(),
    );
    source.push_str(header);
    for asset in SHARED_ASSETS {
        source.push_str(asset);
        source.push('\n');
    }
    source.push_str(entry_asset);
    source.push('\n');
    source.push_str(entry_line);
    source.push_str(&max_message_bytes.to_string());
    source.push_str(", process);\n");
    source
}

/// The per-call child eval source (the entry runs `runNodeMain`).
#[must_use]
pub fn process_eval_source(max_message_bytes: u32) -> String {
    assemble(
        PROCESS_HEADER,
        PROCESS_ASSET,
        "await Ptc.runNodeMain(Ptc.openInheritedControlChannel(), ",
        max_message_bytes,
    )
}

/// The persistent REPL child eval source (the entry runs
/// `runPersistentMain`).
#[must_use]
pub fn persistent_eval_source(max_message_bytes: u32) -> String {
    assemble(
        PERSISTENT_HEADER,
        PERSISTENT_ASSET,
        "await Ptc.runPersistentMain(Ptc.openInheritedControlChannel(), ",
        max_message_bytes,
    )
}

/// The dsh `bootstrapArgs` twin: the arguments following the resolved
/// executable (and, for node-script, the heap flag).
///
/// # Errors
///
/// Returns the dsh refusal when a persistent process selects the
/// embedded carrier.
pub fn bootstrap_args(
    launch: &LaunchConfig,
    max_message_bytes: u32,
    persistent: bool,
) -> Result<Vec<String>, String> {
    match launch.kind {
        LaunchKind::Embedded => {
            if persistent {
                return Err("Persistent PTC requires a node-script launch".to_owned());
            }
            Ok(vec![max_message_bytes.to_string()])
        }
        LaunchKind::NodeScript => Ok(launch.bootstrap_path.as_ref().map_or_else(
            || {
                vec![
                    "--experimental-vm-modules".to_owned(),
                    "--input-type=module".to_owned(),
                    "--eval".to_owned(),
                    if persistent {
                        persistent_eval_source(max_message_bytes)
                    } else {
                        process_eval_source(max_message_bytes)
                    },
                ]
            },
            |path| vec![path.clone(), max_message_bytes.to_string()],
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The concatenated asset bodies must stay import/export-free:
    /// every cross-file reference resolves through `Ptc`, and the only
    /// module syntax in the bundle is the generated header line.
    #[test]
    fn assets_carry_no_module_syntax() {
        for asset in SHARED_ASSETS
            .iter()
            .chain([PROCESS_ASSET, PERSISTENT_ASSET].iter())
        {
            for line in asset.lines() {
                let trimmed = line.trim_start();
                assert!(
                    !trimmed.starts_with("import ") && !trimmed.starts_with("export "),
                    "asset uses module syntax: {trimmed:.60}"
                );
            }
        }
    }

    #[test]
    fn process_source_uses_run_node_main_entry() {
        let source = process_eval_source(1_024);
        assert!(source.starts_with(PROCESS_HEADER));
        assert!(
            source.contains(
                "await Ptc.runNodeMain(Ptc.openInheritedControlChannel(), 1024, process);"
            )
        );
        assert!(
            source.contains("Ptc.stripProgram"),
            "D1 child-side strip is wired"
        );
        assert!(!source.contains("runPersistentMain"));
    }

    #[test]
    fn persistent_source_uses_repl_entry() {
        let source = persistent_eval_source(4_096);
        assert!(source.starts_with(PERSISTENT_HEADER));
        assert!(source.contains(
            "await Ptc.runPersistentMain(Ptc.openInheritedControlChannel(), 4096, process);"
        ));
        assert!(
            source.contains("Ptc.stripProgram"),
            "D1 per-evaluation strip is wired"
        );
        assert!(!source.contains("await Ptc.runNodeMain"));
    }

    #[test]
    fn shared_vocabulary_reaches_both_bundles() {
        for source in [process_eval_source(64), persistent_eval_source(64)] {
            for marker in [
                "Ptc.clearProgramEnvironment",
                "Ptc.jsonStringBytesUpTo",
                "Ptc.decodePtcJsonWire",
                "Ptc.encodePtcJsonWire",
                "Ptc.JsonChannel",
                "Ptc.LogBuffer",
                "Ptc.makeNamespaces",
                "Ptc.openInheritedControlChannel",
                "DSH_SUBPROCESS_CONTROL",
            ] {
                assert!(source.contains(marker), "missing {marker}");
            }
        }
    }

    #[test]
    fn bootstrap_args_follow_the_launch_kind() {
        // Embedded: one argv carrying the frame limit; the heap flag
        // rides NODE_OPTIONS instead (dsh launch.ts:48).
        let embedded = LaunchConfig {
            kind: LaunchKind::Embedded,
            executable: "/opt/worker".to_owned(),
            bootstrap_path: None,
        };
        assert_eq!(
            bootstrap_args(&embedded, 2_048, false),
            Ok(vec!["2048".to_owned()])
        );
        assert_eq!(
            bootstrap_args(&embedded, 2_048, true).unwrap_err(),
            "Persistent PTC requires a node-script launch"
        );

        // node-script with an explicit preinstalled bootstrap passes the
        // path and the frame limit.
        let explicit = LaunchConfig {
            kind: LaunchKind::NodeScript,
            executable: "node".to_owned(),
            bootstrap_path: Some("/opt/ptc/process.js".to_owned()),
        };
        assert_eq!(
            bootstrap_args(&explicit, 2_048, false),
            Ok(vec!["/opt/ptc/process.js".to_owned(), "2048".to_owned()])
        );

        // Omission maps the package bootstrap into the execution world:
        // the source form inlines the frame limit (dsh launch.ts:66-74).
        let source = LaunchConfig {
            kind: LaunchKind::NodeScript,
            executable: "node".to_owned(),
            bootstrap_path: None,
        };
        let args = bootstrap_args(&source, 2_048, false).expect("source carrier");
        assert_eq!(args[0], "--experimental-vm-modules");
        assert_eq!(args[1], "--input-type=module");
        assert_eq!(args[2], "--eval");
        assert!(args[3].contains("Ptc.runNodeMain"));
        assert!(args[3].contains("2048"));
        let persistent = bootstrap_args(&source, 2_048, true).expect("persistent source");
        assert!(persistent[3].contains("Ptc.runPersistentMain"));
    }
}
