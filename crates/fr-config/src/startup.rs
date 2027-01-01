//! Headless startup facts for the restricted patch-expression subset.
//!
//! dsh's headless bundle evaluates `!!js ctx.headlessStartup.additionalWritableRoots`
//! on the `sandbox-policy` row (the CLI `--add-dir` grants become config-level
//! writable roots). fr compiles its layered config before the entry plugin
//! parses argv, so the host extracts the same facts with a conservative scan
//! of the app argv before compiling a headless profile. The scan mirrors the
//! commander option grammar of `fr-headless/src/startup.rs`; an invocation the
//! entry parser would reject (unknown option, missing value, help, invalid
//! `--add-dir`) yields no facts, so the config row stays at its default and
//! the entry plugin reports the real usage error unchanged.

use std::path::Path;

/// The startup facts the config expression subset may read.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct HeadlessStartupFacts {
    /// Valid, deduplicated `--add-dir` absolute paths in first-occurrence
    /// order; `None` when the invocation carries none (or is not parseable).
    pub additional_writable_roots: Option<Vec<String>>,
}

/// Extracts the headless startup facts from the app argv snapshot.
#[must_use]
pub fn headless_startup_facts(argv: &[String]) -> HeadlessStartupFacts {
    let mut roots: Vec<String> = Vec::new();
    let mut index = 0;
    while index < argv.len() {
        let argument = argv[index].as_str();
        if argument == "--" {
            break;
        }
        if matches!(argument, "-h" | "--help") {
            return HeadlessStartupFacts::default();
        }
        if argument == "--json" {
            index += 1;
            continue;
        }
        if argument.starts_with("--")
            && let Some((flag, value)) = argument.split_once('=')
        {
            match flag {
                "--session-id" | "--permission-mode" | "--approval-policy" => {
                    index += 1;
                    continue;
                }
                "--add-dir" => {
                    if !absolute_directory(value) {
                        return HeadlessStartupFacts::default();
                    }
                    push_unique(&mut roots, value);
                    index += 1;
                    continue;
                }
                _ => return HeadlessStartupFacts::default(),
            }
        }
        match argument {
            "--session-id" | "--permission-mode" | "--approval-policy" => {
                if index + 1 >= argv.len() {
                    return HeadlessStartupFacts::default();
                }
                index += 2;
            }
            "--add-dir" => {
                if index + 1 >= argv.len() {
                    return HeadlessStartupFacts::default();
                }
                let value = argv[index + 1].as_str();
                if !absolute_directory(value) {
                    return HeadlessStartupFacts::default();
                }
                push_unique(&mut roots, value);
                index += 2;
            }
            _ if argument.len() > 1 && argument.starts_with('-') && !negative_number(argument) => {
                // An unknown option makes the whole invocation a usage error;
                // never inject grants from a command the entry will reject.
                return HeadlessStartupFacts::default();
            }
            _ => index += 1,
        }
    }
    if roots.is_empty() {
        HeadlessStartupFacts::default()
    } else {
        HeadlessStartupFacts {
            additional_writable_roots: Some(roots),
        }
    }
}

/// The entry parser's absolute execution-world directory check.
fn absolute_directory(path: &str) -> bool {
    !path.contains('\0') && Path::new(path).is_absolute()
}

/// Commander's negative-number operand rule (`-5`, `-1.5e2`): such tokens are
/// task words, not unknown options.
fn negative_number(argument: &str) -> bool {
    let Some(body) = argument.strip_prefix('-') else {
        return false;
    };
    let (mantissa, exponent) = match body.split_once(['e', 'E']) {
        Some((mantissa, exponent)) => (mantissa, Some(exponent)),
        None => (body, None),
    };
    if let Some(exponent) = exponent {
        let digits = exponent
            .strip_prefix('+')
            .or_else(|| exponent.strip_prefix('-'))
            .unwrap_or(exponent);
        if digits.is_empty() || !digits.chars().all(|c| c.is_ascii_digit()) {
            return false;
        }
    }
    match mantissa.split_once('.') {
        Some((whole, fraction)) => {
            !fraction.is_empty()
                && fraction.chars().all(|c| c.is_ascii_digit())
                && whole.chars().all(|c| c.is_ascii_digit())
        }
        None => !mantissa.is_empty() && mantissa.chars().all(|c| c.is_ascii_digit()),
    }
}

fn push_unique(roots: &mut Vec<String>, path: &str) {
    if !roots.iter().any(|known| known == path) {
        roots.push(path.to_owned());
    }
}
