//! Layered file loading stack (PRD 6.1 loading-file semantics; 2026-10-22
//! Q1-Q5 rulings).
//!
//! Assembles the ordered patch layers bottom-up: the built-in entry default
//! bundle, the selected profile's bundle stack and its own patch file, the
//! home patch, and required `--patch` overlays. File semantics mirror dsh's
//! app-boot (profile.ts / profile-context.ts / index.ts): optional patch
//! files are empty layers when absent, overlays are required, parse errors
//! are fail-closed, and known entry names auto-init their profile directory
//! on first use without overwriting existing files.

use std::fs;
use std::path::{Path, PathBuf};

use crate::cond::EvalContext;
use crate::error::{Error, Result};
use crate::patch::{PatchLine, parse_patch_lines};

/// Directory under the fr home holding every profile (dsh `PROFILES_DIR`).
pub const PROFILES_DIR: &str = "profiles";

/// The patch file name shared by the profile patch and the home patch
/// (brand mapping of dsh `PROFILE_PATCH_FILENAME`).
pub const PATCH_FILENAME: &str = "fr.patch.yml";

/// Profile root file name (brand mapping of dsh `PROFILE_ROOT_FILENAME`,
/// profile-boot.ts:88; 2026-10-22 Q23A).
///
/// The root stays an empty entry list: the whole assembly is composed as
/// patch layers, so the root exists only to give boot and the dump the same
/// readable base anchor — dsh writes it on every prepare for the same
/// reason, and its loader include-root role does not exist in fr (the
/// dougong loader takes a whole JSON document).
pub const ROOT_FILENAME: &str = "fr.yml";

/// Root file content rewritten on every prepare (dsh `PROFILE_ROOT_CONFIG`
/// shape, profile-boot.ts:88-93; Q23A). Comment lines are guidance only; the
/// `[]` entry list is the parsed payload.
pub const ROOT_CONFIG: &str = "# 本 profile 的根文件：一份空 entry list。装配树全为补丁层组合：\n# 各 bundle 层，然后本 profile 的 fr.patch.yml，然后 --patch overlays。\n# 请编辑 fr.patch.yml，而非本文件。\n[]\n";

/// The profile manifest file name. dsh derives profiles from `package.json`
/// and pnpm projects; fr owns a dedicated file because there is no npm layer.
pub const MANIFEST_FILENAME: &str = "profile.yml";

/// Headless entry default bundle (M1 minimal set): embedded YAML text parsed
/// through the same [`crate::patch::parse_patch_lines`] path as user patches
/// (Q4A), a single flat `insert` group with config values aligned to the
/// PRD 6.4 table (Q5B). Tool-level config defaults from PRD 6.4
/// (repeat/glob/task-list/bash-timeout) land with the fr-tools-builtin config
/// schema (Phase 16) and are intentionally absent here.
const HEADLESS_BUNDLE_YAML: &str = include_str!("bundles/headless/fr.patch.yml");

/// TUI entry default bundle (M2): the headless set plus the command
/// framework row and the `tui-entry` row.
const TUI_BUNDLE_YAML: &str = include_str!("bundles/tui/fr.patch.yml");

/// TUI preset declarations and development surface (PRD 19.2 entry 146):
/// the built-in `full` preset plus the optional TUI feature rows (worktree,
/// LSP stdio provider, env-gated hooks and SSH providers).
const TUI_PRESETS_YAML: &str = include_str!("bundles/tui/presets.yml");

/// ACP entry default bundle (M3): the headless set plus the runtime MCP
/// mount manager and the `acp-entry` row (no `fr-commands`).
const ACP_BUNDLE_YAML: &str = include_str!("bundles/acp/fr.patch.yml");

/// SDK entry default bundle (M4): the headless set plus the `sdk-entry`
/// row (no `mcp-mount`: the 18.4 method table carries no mount face).
const SDK_BUNDLE_YAML: &str = include_str!("bundles/sdk/fr.patch.yml");

/// Web entry default bundle (M5): the headless set plus the twelve web rows
/// (appendix v3 §9.1 B-case). Layer 1 is always mounted; user patches stack
/// on top as usual.
const WEB_BUNDLE_YAML: &str = include_str!("bundles/web/fr.patch.yml");

/// Web profile preset declarations (W3-b; PRD 19.2 条 52): the four
/// dsh web-app presets projected onto the fr assembly vocabulary. The
/// loader mounts this layer directly after the web bundle (the dsh
/// `presets/*.patch.yml` ordering in `package.json dsh.bundle.patch`).
const WEB_PRESETS_YAML: &str = include_str!("bundles/web/presets.yml");

/// Entry kinds; later milestones extend this set (PRD 20 M2-M5).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EntryKind {
    /// Headless one-shot entry (`fr headless`).
    Headless,
    /// TUI entry (`fr tui`).
    Tui,
    /// ACP server entry (`fr acp`).
    Acp,
    /// SDK server entry (`fr sdk`).
    Sdk,
    /// Web server entry (`fr --profile web`, M5).
    Web,
}

impl EntryKind {
    /// The built-in bundle name mounted as layer 1 for this entry; the dump
    /// labels its layer with the same name.
    #[must_use]
    pub const fn bundle_name(self) -> &'static str {
        match self {
            Self::Headless => "headless",
            Self::Tui => "tui",
            Self::Acp => "acp",
            Self::Sdk => "sdk",
            Self::Web => "web",
        }
    }

    /// Maps a profile name to its entry kind (Q1A: the profile name is the
    /// entry selector; an unlisted name keeps the headless entry).
    #[must_use]
    pub fn for_profile(profile: &str) -> Self {
        match profile {
            "tui" => Self::Tui,
            "acp" => Self::Acp,
            "sdk" => Self::Sdk,
            "web" => Self::Web,
            _ => Self::Headless,
        }
    }
}

/// The selection a stack load is built from.
///
/// Fields: the entry bundle, the selected profile (if any), `--patch`
/// overlays, and the `--from-default-profile` template — the options bag of
/// dsh's `prepareProfile`, mirrored.
#[derive(Debug, Clone, Copy)]
pub struct StackRequest<'a> {
    /// The entry bundle mounted as layer 1.
    pub entry: EntryKind,
    /// The selected profile; `None` builds the entry-only stack (and
    /// refuses `from_default_profile`, which has nothing to replace).
    pub profile: Option<&'a str>,
    /// Required `--patch` overlay files.
    pub overlays: &'a [PathBuf],
    /// Factory template replacing the selected profile before loading.
    pub from_default_profile: Option<&'a str>,
}

/// Built-in bundle YAML by name (profile manifest `bundles:` references).
/// M2 ships the headless and tui entry bundles.
#[must_use]
pub fn builtin_bundle_yaml(name: &str) -> Option<&'static str> {
    match name {
        "headless" => Some(HEADLESS_BUNDLE_YAML),
        "tui" => Some(TUI_BUNDLE_YAML),
        "acp" => Some(ACP_BUNDLE_YAML),
        "sdk" => Some(SDK_BUNDLE_YAML),
        "web" => Some(WEB_BUNDLE_YAML),
        // The web profile's preset declarations (W3-b; PRD 19.2 条 52):
        // a named layer the web boot composes directly after the web
        // bundle (the dsh presets/*.patch.yml file ordering).
        "web-presets" => Some(WEB_PRESETS_YAML),
        // The TUI preset/development layer (PRD 19.2 条 146): mounts the
        // built-in `full` preset and the optional TUI feature rows.
        "tui-presets" => Some(TUI_PRESETS_YAML),
        _ => None,
    }
}

/// The extra bundle layers one entry composes after its own bundle (the
/// dsh `package.json dsh.bundle.patch` file list): web carries its presets
/// layer, TUI carries its own preset/development layer.
#[must_use]
pub fn builtin_bundle_extras(name: &str) -> &'static [&'static str] {
    match name {
        "web" => &["web-presets"],
        "tui" => &["tui-presets"],
        _ => &[],
    }
}

/// Initial `bundles:` list for a profile auto-initialized on first use.
///
/// fr templates start empty: the entry default bundle is always mounted at
/// layer 1, so a profile re-listing it would double-apply the same rows.
/// dsh's template bundles are dsh's layer-1 equivalent (profile.ts:179-195).
#[must_use]
pub fn profile_template_bundles(name: &str) -> Option<&'static [&'static str]> {
    match name {
        "headless" | "tui" | "acp" | "sdk" | "web" => Some(&[]),
        _ => None,
    }
}

/// Validates a profile name per the dsh rule (profile.ts:169-176): empty,
/// `/`, `\`, `.`, `..`, and `node_modules` are rejected.
///
/// # Errors
///
/// Returns [`Error::Profile`] when the name is illegal.
pub fn validate_profile_name(name: &str) -> Result<()> {
    let illegal = name.is_empty()
        || name.contains('/')
        || name.contains('\\')
        || name == "."
        || name == ".."
        || name == "node_modules";
    if illegal {
        return Err(Error::Profile(format!(
            "fr: invalid profile name {}",
            json_quote(name)
        )));
    }
    Ok(())
}

/// One built-in bundle the profile manifest referenced but fr-config could
/// not load (non-fatal; dsh `SkippedBundle` semantics).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SkippedBundle {
    /// The bundle name from the profile manifest.
    pub name: String,
    /// Human-readable failure reason.
    pub reason: String,
}

/// A loaded profile: resolved bundle layers plus the profile's own patch layer.
#[derive(Debug, Clone)]
pub struct LoadedProfile {
    /// Profile name (its directory basename).
    pub name: String,
    /// Profile directory under `<home>/profiles/`.
    pub dir: PathBuf,
    /// Parsed bundle layers in manifest order.
    pub layers: Vec<Vec<PatchLine>>,
    /// Built-in bundle names backing [`Self::layers`], in the same order; the
    /// dump re-parses these raw (shape-only, `!!js` preserved) because the
    /// boot-grade parse evaluates expressions and drops tags.
    pub bundle_names: Vec<String>,
    /// The profile's own patch layer (empty when the file is absent or the
    /// load skipped the user layer).
    pub patch: Vec<PatchLine>,
    /// Built-in bundle names the manifest referenced but fr-config does not ship.
    pub skipped_bundles: Vec<SkippedBundle>,
}

/// Reads a profile manifest: `bundles` (optional, default empty) listing
/// built-in bundle names; unknown keys are rejected (fail-closed).
///
/// # Errors
///
/// Read and not-an-object failures carry dsh's `readProfileManifest`
/// diagnostics verbatim (app-boot profile.ts:617/622); the parse-error text
/// is engine-specific (PRD 19.2 条 19). [`Error::Profile`] further covers a
/// non-string key, `bundles` that is not a list of non-empty strings, or an
/// unknown key.
pub fn read_profile_manifest(bin: &str, dir: &Path) -> Result<Vec<String>> {
    let path = dir.join(MANIFEST_FILENAME);
    let content =
        fr_fs_util::read_to_string_bounded(&path, fr_fs_util::CONFIG_LIMIT, "config read")
            .map_err(|e| {
                Error::Io(format!(
                    "{bin}: failed to read profile manifest {}: {e}",
                    path.display()
                ))
            })?;
    // The parse-error text stays the fr-side wrapper: dsh's manifest is JSON
    // bare-throwing V8 SyntaxErrors, fr's is YAML through serde — engine and
    // format both differ, so this line is engine-specific by design
    // (PRD 19.2 条 19).
    let value: serde_yaml_ng::Value = serde_yaml_ng::from_str(&content)
        .map_err(|e| Error::Profile(format!("failed to parse {}: {e}", path.display())))?;
    let mapping = value.as_mapping().ok_or_else(|| {
        Error::Profile(format!(
            "{bin}: profile manifest {} must hold a JSON object",
            path.display()
        ))
    })?;
    let mut bundles = Vec::new();
    for (key, item) in mapping {
        let key_text = key
            .as_str()
            .ok_or_else(|| Error::Profile(format!("{}: non-string key {key:?}", path.display())))?;
        match key_text {
            "bundles" => {
                let seq = item.as_sequence().ok_or_else(|| {
                    Error::Profile(format!(
                        "{}: bundles must be a list of bundle names",
                        path.display()
                    ))
                })?;
                for entry in seq {
                    let name = entry
                        .as_str()
                        .filter(|text| !text.is_empty())
                        .ok_or_else(|| {
                            Error::Profile(format!(
                                "{}: bundles entries must be non-empty strings",
                                path.display()
                            ))
                        })?;
                    // A duplicated KNOWN bundle name would load the same
                    // bundle twice and die inside the loader with a bare
                    // "duplicate plugin name" that names neither the
                    // profile nor the offending entry — refuse here where
                    // both are known (config.md item 12). A duplicated
                    // unknown name keeps dsh's skip-not-refuse semantics:
                    // unknown bundles skip into skipped_bundles either way,
                    // and the second copy's skip warning is harmless, so
                    // refusing would strand an on-disk manifest on a
                    // behavioral 1:1 divergence (gate finding
                    // parity-regression).
                    if bundles.iter().any(|existing| existing == name)
                        && builtin_bundle_yaml(name).is_some()
                    {
                        return Err(Error::Profile(format!(
                            "{}: duplicate bundle {} in bundles",
                            path.display(),
                            json_quote(name)
                        )));
                    }
                    bundles.push(name.to_owned());
                }
            }
            other => {
                return Err(Error::Profile(format!(
                    "{}: unknown manifest key `{other}`",
                    path.display()
                )));
            }
        }
    }
    Ok(bundles)
}

/// Anchors insert-row names that are explicit relative paths (`./` or `../`
/// prefixes) to `base`, mirroring dsh `anchorInsertedPluginNames`
/// (app-boot index.ts:550-561; 2026-10-22 Q6 ruling). Override rows are
/// matchers and are never touched; names without the explicit prefix stay
/// literal (PRD 6.2).
fn anchor_insert_names(lines: &mut [PatchLine], base: &Path) {
    for line in lines {
        let Some(inserted) = &mut line.insert else {
            continue;
        };
        for row in inserted {
            if let Some(name) = &mut row.name {
                if let Some(rest) = name.strip_prefix("./") {
                    *name = join_lexical(base, Path::new(rest)).display().to_string();
                } else if name.starts_with("../") {
                    *name = join_lexical(base, Path::new(name)).display().to_string();
                }
            }
        }
    }
}

/// Lexically joins `base` and `rel`, collapsing `.` and `..` without touching
/// the filesystem (same shape as dsh's `path.resolve`).
///
/// Absolute bases clamp at the root the way `path.resolve` does: a `..` that
/// would climb past `Component::RootDir` (or a Windows `Prefix`) leaves the
/// root in place, so the result stays absolute instead of degrading into a
/// relative path resolved against the process cwd.
pub(crate) fn join_lexical(base: &Path, rel: &Path) -> PathBuf {
    let mut parts: Vec<std::ffi::OsString> = Vec::new();
    // The number of leading components that form the root anchor (`/`, a
    // Windows drive prefix plus root, or nothing for a relative base). A
    // `..` may not pop any of them.
    let mut anchor = 0usize;
    let mut still_leading = true;
    for component in base.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::Prefix(_) | std::path::Component::RootDir if still_leading => {
                parts.push(component.as_os_str().to_owned());
                anchor = parts.len();
            }
            other => {
                still_leading = false;
                parts.push(other.as_os_str().to_owned());
            }
        }
    }
    for component in rel.components() {
        match component {
            std::path::Component::CurDir => {}
            std::path::Component::ParentDir => {
                if parts.len() > anchor {
                    parts.pop();
                }
            }
            other => parts.push(other.as_os_str().to_owned()),
        }
    }
    parts.into_iter().collect()
}

/// The directory a patch file's relative insert names anchor to: the file's
/// parent, made absolute against the cwd when relative (dsh
/// `dirname(resolve(file))`).
pub(crate) fn anchor_base(path: &Path) -> PathBuf {
    let dir = path
        .parent()
        .map_or_else(|| PathBuf::from("."), Path::to_path_buf);
    if dir.is_absolute() {
        return dir;
    }
    match std::env::current_dir() {
        Ok(cwd) => cwd.join(dir),
        Err(_) => dir,
    }
}

/// Loads an optional patch file: absent = `None` (empty layer), any other
/// read failure or a parse error is fatal (dsh `loadOptionalPatches`).
/// Insert-row relative names anchor to the file's directory (Q6).
///
/// # Errors
///
/// [`Error::Io`] with dsh's verbatim read diagnostic when the file exists
/// but cannot be read; parse errors propagate from [`parse_patch_lines`].
pub fn load_optional_patches(
    bin: &str,
    path: &Path,
    ctx: &EvalContext,
) -> Result<Option<Vec<PatchLine>>> {
    let content =
        match fr_fs_util::read_to_string_bounded(path, fr_fs_util::CONFIG_LIMIT, "config read") {
            Ok(content) => content,
            Err(e) if e.is_not_found() => return Ok(None),
            Err(e) => {
                return Err(Error::Io(format!(
                    "{bin}: failed to read patches {}: {e}",
                    path.display()
                )));
            }
        };
    let mut lines = parse_patch_lines(&content, ctx, path, "patches", bin)?;
    anchor_insert_names(&mut lines, &anchor_base(path));
    Ok(Some(lines))
}

/// Loads a required `--patch` overlay (dsh `loadOverlayPatches`).
///
/// The caller named this file, so its absence is a misconfiguration and fails
/// startup. Insert-row relative names anchor to the file's directory (Q6).
///
/// # Errors
///
/// [`Error::Io`] with dsh's verbatim read diagnostic when the file cannot
/// be read (including absence); parse errors propagate from
/// [`parse_patch_lines`].
pub fn load_required_overlay(bin: &str, path: &Path, ctx: &EvalContext) -> Result<Vec<PatchLine>> {
    let content = fr_fs_util::read_to_string_bounded(path, fr_fs_util::CONFIG_LIMIT, "config read")
        .map_err(|e| {
            Error::Io(format!(
                "{bin}: failed to read overlay {}: {e}",
                path.display()
            ))
        })?;
    let mut lines = parse_patch_lines(&content, ctx, path, "overlay", bin)?;
    anchor_insert_names(&mut lines, &anchor_base(path));
    Ok(lines)
}

/// Profile patch template written when a profile directory is initialized.
const PATCH_TEMPLATE: &str = "# 本 profile 的补丁层，应用于所有 bundle 层之后：\n# 顶层 YAML 数组（id 定向 config 覆盖、disabled、insert 列表；允许 !!js 表达式）。\n[]\n";

/// Initializes a profile directory: creates it plus the manifest and an empty
/// patch template. Existing files are never touched, so re-running is a
/// no-op on an initialized profile (dsh `initProfile`).
///
/// # Errors
///
/// [`Error::Io`] when the directory or either template cannot be written.
pub fn init_profile(dir: &Path, template_bundles: &[&str]) -> Result<()> {
    fs::create_dir_all(dir)
        .map_err(|e| Error::Io(format!("failed to create {}: {e}", dir.display())))?;
    let manifest_path = dir.join(MANIFEST_FILENAME);
    if !manifest_path.exists() {
        fs::write(&manifest_path, render_manifest_template(template_bundles))
            .map_err(|e| Error::Io(format!("failed to write {}: {e}", manifest_path.display())))?;
    }
    let patch_path = dir.join(PATCH_FILENAME);
    if !patch_path.exists() {
        fs::write(&patch_path, PATCH_TEMPLATE)
            .map_err(|e| Error::Io(format!("failed to write {}: {e}", patch_path.display())))?;
    }
    Ok(())
}

/// Renders the manifest template with the given initial `bundles:` list.
fn render_manifest_template(template_bundles: &[&str]) -> String {
    let mut text = String::from(
        "# bundles: 宿主内置命名 bundle 列表，自底向上叠加于入口默认 bundle 之上。\nbundles:",
    );
    if template_bundles.is_empty() {
        text.push_str(" []\n");
    } else {
        text.push('\n');
        for name in template_bundles {
            text.push_str("  - ");
            text.push_str(name);
            text.push('\n');
        }
    }
    text
}

/// Loads a profile: validates the name and auto-initializes from the template
/// on first use.
///
/// Bundle layers resolve per the manifest; unknown bundle names are skipped
/// non-fatally; the profile's own patch file parses to the `patch` layer
/// unless `user_layer` is false (dsh `prepareProfile`'s `{ userLayer }`
/// option: the default dump skips the user layer entirely, never reading or
/// parsing `fr.patch.yml`); manifest errors are fatal.
///
/// # Errors
///
/// [`Error::Profile`] for illegal names, unknown profiles, and manifest
/// violations; [`Error::Io`] for read failures; patch parse errors propagate.
pub fn load_profile(
    bin: &str,
    home: &Path,
    name: &str,
    user_layer: bool,
    ctx: &EvalContext,
) -> Result<LoadedProfile> {
    validate_profile_name(name)?;
    let dir = home.join(PROFILES_DIR).join(name);
    let manifest_path = dir.join(MANIFEST_FILENAME);
    if !manifest_path.exists() {
        match profile_template_bundles(name) {
            Some(bundles) => init_profile(&dir, bundles)?,
            None => {
                return Err(Error::Profile(format!(
                    "{bin}: profile {} does not exist",
                    json_quote(name)
                )));
            }
        }
    }
    let bundles = read_profile_manifest(bin, &dir)?;
    let mut layers = Vec::new();
    let mut bundle_names = Vec::new();
    let mut skipped_bundles = Vec::new();
    for bundle in bundles {
        match builtin_bundle_yaml(&bundle) {
            Some(yaml) => {
                layers.push(parse_patch_lines(
                    yaml,
                    ctx,
                    Path::new(&bundle),
                    "patches",
                    bin,
                )?);
                bundle_names.push(bundle);
            }
            None => skipped_bundles.push(SkippedBundle {
                name: bundle,
                reason: "not a built-in bundle name".to_owned(),
            }),
        }
    }
    let patch = if user_layer {
        load_optional_patches(bin, &dir.join(PATCH_FILENAME), ctx)?.unwrap_or_default()
    } else {
        Vec::new()
    };
    Ok(LoadedProfile {
        name: name.to_owned(),
        dir,
        layers,
        bundle_names,
        patch,
        skipped_bundles,
    })
}

/// Prepares a profile for boot or dump (dsh `prepareProfile`,
/// profile-boot.ts:194-201; 2026-10-22 Q23A/Q20A).
///
/// A `from_default_profile` template first replaces the existing profile
/// directory (staging rename dance, dsh `initializeProfileFromDefault`); the
/// profile then loads with or without its user patch layer; finally the root
/// file ([`ROOT_FILENAME`]) is rewritten unconditionally so boot and the
/// dump anchor on the same readable base.
///
/// # Errors
///
/// Propagates [`load_profile`] errors; unknown replacement templates and
/// shipped-name targets are rejected (see
/// [`initialize_profile_from_default`]); root write failures are
/// [`Error::Io`].
pub fn prepare_profile(
    bin: &str,
    home: &Path,
    name: &str,
    user_layer: bool,
    from_default_profile: Option<&str>,
    warn: &dyn Fn(&str),
    ctx: &EvalContext,
) -> Result<LoadedProfile> {
    if let Some(template) = from_default_profile {
        initialize_profile_from_default(home, name, template, warn)?;
    }
    let loaded = load_profile(bin, home, name, user_layer, ctx)?;
    let root = loaded.dir.join(ROOT_FILENAME);
    fs::write(&root, ROOT_CONFIG)
        .map_err(|e| Error::Io(format!("failed to write {}: {e}", root.display())))?;
    Ok(loaded)
}

/// Shipped (built-in) profile names — the entry kinds. Replacement targets
/// colliding with these (case-insensitively) are rejected; kept in sync with
/// [`profile_template_bundles`], which a unit test asserts below.
const SHIPPED_PROFILE_NAMES: &[&str] = &["headless", "tui", "acp", "sdk"];

/// Quotes a string the way dsh embeds it in diagnostics (`JSON.stringify`),
/// so the user-visible text matches byte for byte. `serde_json` applies the
/// exact `JSON.stringify` escape scheme (short `\b`/`\f`/`\n`/`\r`/`\t`
/// forms, `\u00xx` for the remaining controls) and never fails on `&str`.
pub(crate) fn json_quote(text: &str) -> String {
    serde_json::to_string(text).expect("serde_json cannot fail to serialize a string slice")
}

/// Replaces the named custom profile with a fresh copy of one shipped
/// template (dsh `initializeProfileFromDefault`, profile-boot.ts:102-165;
/// Q20A/Q23A).
///
/// Only the template's bundle list is copied; local state from a same-named
/// profile is not read. The new profile assembles in a `.<name>.staging-*`
/// directory beside the profiles directory and moves into place; only then
/// is the previous directory removed. A failed move restores the previous
/// directory; when restoring also fails, the error names the staging path
/// holding it.
///
/// # Errors
///
/// [`Error::Profile`] for an unknown template, a shipped-name target
/// (compared without case), or a concurrent recreation; [`Error::Io`] for
/// file-system failures.
pub fn initialize_profile_from_default(
    home: &Path,
    name: &str,
    from_default_profile: &str,
    warn: &dyn Fn(&str),
) -> Result<()> {
    validate_profile_name(name)?;
    let Some(template_bundles) = profile_template_bundles(from_default_profile) else {
        // dsh sorts the expected keys; the const is kept sorted.
        let expected = SHIPPED_PROFILE_NAMES
            .iter()
            .map(|value| json_quote(value))
            .collect::<Vec<_>>()
            .join(", ");
        return Err(Error::Profile(format!(
            "fr: unknown default profile {}; expected one of {expected}",
            json_quote(from_default_profile)
        )));
    };
    // Case-insensitive file systems resolve a case variant such as `Headless`
    // to the shipped directory, so the target check ignores case too.
    if let Some(shipped) = SHIPPED_PROFILE_NAMES
        .iter()
        .find(|shipped| shipped.eq_ignore_ascii_case(name))
    {
        return Err(Error::Profile(format!(
            "fr: profile {} names shipped profile {} and cannot be a custom profile target; \
             omit --from-default-profile to use it",
            json_quote(name),
            json_quote(shipped)
        )));
    }
    let profiles_dir = home.join(PROFILES_DIR);
    let dir = profiles_dir.join(name);
    // The staging directory sits beside the target so both renames stay on
    // one filesystem; pid plus wall-clock nanos stand in for mkdtemp's random
    // suffix (uniqueness for concurrent replaces is best-effort, matching the
    // dsh concurrency caveat).
    let staging = profiles_dir.join(format!(
        ".{name}.staging-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or_else(|_| 0, |d| d.as_nanos()),
    ));
    fs::create_dir_all(&profiles_dir)
        .map_err(|e| Error::Io(format!("failed to create {}: {e}", profiles_dir.display())))?;
    let fresh = staging.join("new").join(name);
    if let Err(error) = init_profile(&fresh, template_bundles) {
        // Nothing was moved yet, so the previous profile does not live in the
        // staging directory and dsh's outer catch would remove it.
        let _ = fs::remove_dir_all(&staging);
        return Err(error);
    }
    let previous = staging.join("previous");
    let moved = match fs::rename(&dir, &previous) {
        Ok(()) => true,
        // An absent target is a fresh create, not an error.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
        Err(e) => {
            // The previous profile does not live in staging; dsh's outer
            // catch removes the staging directory.
            let _ = fs::remove_dir_all(&staging);
            return Err(Error::Io(format!(
                "failed to move {} to {}: {e}",
                dir.display(),
                previous.display()
            )));
        }
    };
    if let Err(error) = fs::rename(&fresh, &dir) {
        if dir.exists() {
            // Windows reports EPERM instead of EEXIST here, so the target's
            // state identifies a concurrent winner (dsh comment).
            let _ = fs::remove_dir_all(&previous);
            // The concurrent winner superseded the previous profile, so it no
            // longer lives in staging and dsh's outer catch removes it.
            let _ = fs::remove_dir_all(&staging);
            return Err(Error::Profile(format!(
                "fr: profile {} was recreated concurrently at {}",
                json_quote(name),
                dir.display()
            )));
        }
        if moved && let Err(restore_error) = fs::rename(&previous, &dir) {
            // The previous profile still lives in staging; dsh keeps the
            // directory in exactly this case so nothing is lost.
            return Err(Error::Io(format!(
                "fr: profile replacement failed and {} could not be restored from {}: \
                 move error {error}; restore error {restore_error}",
                dir.display(),
                previous.display()
            )));
        }
        // The previous profile is back in place (or never existed), so the
        // staging copy is garbage; dsh's outer catch removes it.
        let _ = fs::remove_dir_all(&staging);
        return Err(Error::Io(format!(
            "failed to move {} to {}: {error}",
            fresh.display(),
            dir.display()
        )));
    }
    if let Err(error) = fs::remove_dir_all(&staging) {
        // The replacement is complete; leftover files only occupy space.
        warn(&format!(
            "fr: replaced profile {} but could not remove {}: {error}",
            json_quote(name),
            staging.display()
        ));
    }
    Ok(())
}

/// The ordered layer stack for one launch.
#[derive(Debug, Clone)]
pub struct StackOutcome {
    /// Patch layers in application order (later layers override earlier ones).
    pub layers: Vec<Vec<PatchLine>>,
    /// Non-fatal skips collected while loading profile bundle layers.
    pub skipped_bundles: Vec<SkippedBundle>,
}

/// Assembles the ordered patch layers bottom-up (PRD 6.1): the entry default
/// bundle, then the selected profile (bundle stack + own patch), then the
/// home patch, then required `--patch` overlays.
///
/// A selected profile goes through [`prepare_profile`], so boot and the dump
/// anchor on the same freshly rewritten root file (Q23A) and a
/// `from_default_profile` template replaces the profile before loading
/// (Q20A, shared with the dump).
///
/// # Errors
///
/// Fails on `from_default_profile` without a selected profile
/// (`--from-default-profile requires --profile` — dsh `resolveBoot` refuses
/// the combination at the CLI before this layer runs, so the message is
/// fr's own), illegal profile names, unknown profiles, replacement template
/// errors, manifest errors, unreadable files, required overlay absence, and
/// patch parse errors — parse and required-file failures are fail-closed
/// (startup dies).
pub fn load_stack(
    bin: &str,
    home: &Path,
    request: StackRequest<'_>,
    warn: &dyn Fn(&str),
    ctx: &EvalContext,
) -> Result<StackOutcome> {
    let StackRequest {
        entry,
        profile,
        overlays,
        from_default_profile,
    } = request;
    if profile.is_none() && from_default_profile.is_some() {
        return Err(Error::Profile(
            "--from-default-profile requires --profile".to_owned(),
        ));
    }
    let entry_yaml = match entry {
        EntryKind::Headless => HEADLESS_BUNDLE_YAML,
        EntryKind::Tui => TUI_BUNDLE_YAML,
        EntryKind::Acp => ACP_BUNDLE_YAML,
        EntryKind::Sdk => SDK_BUNDLE_YAML,
        EntryKind::Web => WEB_BUNDLE_YAML,
    };
    let entry_name = entry.bundle_name().to_owned();
    let mut layers = vec![parse_patch_lines(
        entry_yaml,
        ctx,
        Path::new(&entry_name),
        "patches",
        bin,
    )?];
    // The entry's extra bundle layers (the dsh `dsh.bundle.patch` file
    // list; the web profile carries the presets layer, W3-b 条 52).
    for extra in builtin_bundle_extras(&entry_name) {
        let yaml = builtin_bundle_yaml(extra).ok_or_else(|| {
            Error::Profile(format!("built-in bundle {extra} is absent from this build"))
        })?;
        layers.push(parse_patch_lines(
            yaml,
            ctx,
            Path::new(extra),
            "patches",
            bin,
        )?);
    }
    // `profile_patch` stays `None` without a selected profile so no phantom
    // empty layer is appended.
    let (profile_layers, profile_patch, skipped_bundles) = match profile {
        Some(name) => {
            let loaded = prepare_profile(bin, home, name, true, from_default_profile, warn, ctx)?;
            (loaded.layers, Some(loaded.patch), loaded.skipped_bundles)
        }
        None => (Vec::new(), None, Vec::new()),
    };
    layers.extend(profile_layers);
    layers.extend(profile_patch);
    if let Some(mut home_layer) = load_optional_patches(bin, &home.join(PATCH_FILENAME), ctx)? {
        // The home patch is the settings document: its sparse row configs
        // compose over the base row config instead of replacing it wholesale
        // (the effective value the settings write schema check validates).
        let mut base_rows = crate::patch::compose(&layers).rows;
        crate::patch::merge_user_patch_configs(&mut home_layer, &mut base_rows);
        layers.push(home_layer);
    }
    for overlay in overlays {
        layers.push(load_required_overlay(bin, overlay, ctx)?);
    }
    Ok(StackOutcome {
        layers,
        skipped_bundles,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::patch::compose;
    use serde_json::Value;

    /// Creates a unique temp directory used as an fr home; removes it on drop.
    struct TempHome {
        dir: PathBuf,
    }

    impl TempHome {
        fn new(label: &str) -> Self {
            let dir = std::env::temp_dir()
                .join(format!("fr-config-stack-{label}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir failed: {e}"));
            Self { dir }
        }

        fn path(&self) -> &Path {
            &self.dir
        }
    }

    impl Drop for TempHome {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.dir);
        }
    }

    #[test]
    fn profile_name_validation_rejects_dsh_rules() {
        for bad in ["", "a/b", "a\\b", ".", "..", "node_modules"] {
            assert!(
                validate_profile_name(bad).is_err(),
                "name {bad:?} must be rejected"
            );
        }
        validate_profile_name("work").unwrap_or_else(|e| panic!("valid name rejected: {e}"));
    }

    #[test]
    fn optional_patch_absent_is_empty_layer() {
        let home = TempHome::new("opt");
        let absent =
            load_optional_patches("fr", &home.path().join("nope.yml"), &EvalContext::neutral())
                .unwrap_or_else(|e| panic!("absent file must be Ok(None): {e}"));
        assert!(absent.is_none());
        let present = home.path().join("patch.yml");
        fs::write(&present, "- id: llm-primary\n  disabled: true\n")
            .unwrap_or_else(|e| panic!("write failed: {e}"));
        let layer = load_optional_patches("fr", &present, &EvalContext::neutral())
            .unwrap_or_else(|e| panic!("present file must parse: {e}"));
        assert_eq!(layer.expect("some").len(), 1);
    }

    #[test]
    fn optional_patch_parse_error_is_fatal() {
        let home = TempHome::new("opt-bad");
        let path = home.path().join("bad.yml");
        fs::write(&path, "- id: a\n  bogus: 1\n").unwrap_or_else(|e| panic!("write failed: {e}"));
        assert!(
            load_optional_patches("fr", &path, &EvalContext::neutral()).is_err(),
            "parse errors must fail closed"
        );
    }

    #[test]
    fn required_overlay_absent_fails_startup() {
        let home = TempHome::new("overlay");
        let outcome = load_required_overlay(
            "fr",
            &home.path().join("ghost.yml"),
            &EvalContext::neutral(),
        );
        assert!(outcome.is_err(), "missing overlay must fail");
    }

    #[test]
    fn manifest_schema_is_strict() {
        let home = TempHome::new("manifest");
        let dir = home.path().join(PROFILES_DIR).join("work");
        fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir failed: {e}"));
        let manifest = dir.join(MANIFEST_FILENAME);
        fs::write(&manifest, "bundles: [headless]\n")
            .unwrap_or_else(|e| panic!("write failed: {e}"));
        let bundles = read_profile_manifest("fr", &dir)
            .unwrap_or_else(|e| panic!("valid manifest failed: {e}"));
        assert_eq!(bundles, vec!["headless".to_owned()]);
        fs::write(&manifest, "bogus: 1\n").unwrap_or_else(|e| panic!("write failed: {e}"));
        assert!(
            read_profile_manifest("fr", &dir).is_err(),
            "unknown key rejected"
        );
        fs::write(&manifest, "bundles: [\"\"]\n").unwrap_or_else(|e| panic!("write failed: {e}"));
        assert!(
            read_profile_manifest("fr", &dir).is_err(),
            "empty name rejected"
        );
        // A duplicated bundle name refuses at the manifest, where the
        // profile path and the offending name are both known — not inside
        // the loader's bare "duplicate plugin name" (config.md item 12).
        fs::write(&manifest, "bundles: [headless, headless]\n")
            .unwrap_or_else(|e| panic!("write failed: {e}"));
        let error = read_profile_manifest("fr", &dir).expect_err("duplicate bundle refuses");
        let message = error.to_string();
        assert!(
            message.contains("duplicate bundle \"headless\" in bundles"),
            "dedup refusal expected, got: {message}"
        );
        assert!(
            message.contains("profile.yml"),
            "the refusal names the manifest path, got: {message}"
        );
        // A duplicated UNKNOWN bundle keeps dsh's skip-not-refuse
        // semantics: unknown names skip into skipped_bundles either way
        // (gate finding parity-regression).
        fs::write(&manifest, "bundles: [x-nope, x-nope]\n")
            .unwrap_or_else(|e| panic!("write failed: {e}"));
        let unknown_dupe = read_profile_manifest("fr", &dir)
            .unwrap_or_else(|e| panic!("unknown duplicate must not refuse: {e}"));
        assert_eq!(unknown_dupe, vec!["x-nope".to_owned(), "x-nope".to_owned()]);
        fs::write(&manifest, "- a\n- b\n").unwrap_or_else(|e| panic!("write failed: {e}"));
        assert!(
            read_profile_manifest("fr", &dir).is_err(),
            "non-mapping manifest rejected"
        );
        fs::write(&manifest, "bundles: [a]\nbundles: [b]\n")
            .unwrap_or_else(|e| panic!("write failed: {e}"));
        assert!(
            read_profile_manifest("fr", &dir).is_err(),
            "duplicate keys must be rejected, not silently last-wins"
        );
    }

    #[test]
    fn invalid_name_leaves_no_filesystem_side_effects() {
        let home = TempHome::new("no-side-effect");
        for bad in ["", "a/b", ".", "node_modules"] {
            assert!(
                validate_profile_name(bad).is_err(),
                "{bad:?} must be rejected"
            );
        }
        assert!(
            !home.path().join(PROFILES_DIR).exists(),
            "rejected names must not touch the filesystem"
        );
    }

    #[test]
    fn unknown_manifest_bundle_is_skipped_non_fatal() {
        let home = TempHome::new("skip");
        let dir = home.path().join(PROFILES_DIR).join("work");
        fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir failed: {e}"));
        fs::write(dir.join(MANIFEST_FILENAME), "bundles: [headless, nope]\n")
            .unwrap_or_else(|e| panic!("write failed: {e}"));
        let loaded = load_profile("fr", home.path(), "work", true, &EvalContext::neutral())
            .unwrap_or_else(|e| panic!("load failed: {e}"));
        assert_eq!(loaded.layers.len(), 1, "only the known bundle loads");
        assert_eq!(loaded.skipped_bundles.len(), 1);
        assert_eq!(loaded.skipped_bundles[0].name, "nope");
    }

    #[test]
    fn init_profile_is_idempotent_and_never_overwrites() {
        let home = TempHome::new("init");
        let dir = home.path().join(PROFILES_DIR).join("work");
        init_profile(&dir, &[]).unwrap_or_else(|e| panic!("init failed: {e}"));
        let manifest = dir.join(MANIFEST_FILENAME);
        assert!(manifest.exists() && dir.join(PATCH_FILENAME).exists());
        let custom = "bundles: [headless]\n";
        fs::write(&manifest, custom).unwrap_or_else(|e| panic!("write failed: {e}"));
        init_profile(&dir, &[]).unwrap_or_else(|e| panic!("second init failed: {e}"));
        let content = fs::read_to_string(&manifest).unwrap_or_else(|e| panic!("read failed: {e}"));
        assert_eq!(content, custom, "re-init must not overwrite");
    }

    #[test]
    fn fresh_headless_profile_auto_inits() {
        let home = TempHome::new("auto");
        let loaded = load_profile("fr", home.path(), "headless", true, &EvalContext::neutral())
            .unwrap_or_else(|e| panic!("auto-init failed: {e}"));
        assert!(
            home.path()
                .join(PROFILES_DIR)
                .join("headless")
                .join(MANIFEST_FILENAME)
                .exists(),
            "manifest must be created"
        );
        assert!(loaded.layers.is_empty(), "template bundles start empty");
        assert!(loaded.patch.is_empty(), "template patch parses to no rows");
        assert!(
            loaded.skipped_bundles.is_empty(),
            "no skips expected: {:?}",
            loaded.skipped_bundles
        );
    }

    #[test]
    fn unknown_profile_name_errors() {
        let home = TempHome::new("ghost");
        let outcome = load_profile("fr", home.path(), "ghost", true, &EvalContext::neutral());
        assert!(outcome.is_err(), "unknown profile must fail");
    }

    #[test]
    fn stack_layers_ordered_bottom_up() {
        let home = TempHome::new("order");
        // Profile with one override row (auto-init then patch the patch file).
        let profile_dir = home.path().join(PROFILES_DIR).join("headless");
        init_profile(
            &profile_dir,
            profile_template_bundles("headless").unwrap_or(&[]),
        )
        .unwrap_or_else(|e| panic!("init failed: {e}"));
        fs::write(
            profile_dir.join(PATCH_FILENAME),
            "- id: llm-primary\n  config:\n    model: from-profile\n",
        )
        .unwrap_or_else(|e| panic!("write failed: {e}"));
        // Home patch flips the same row.
        fs::write(
            home.path().join(PATCH_FILENAME),
            "- id: llm-primary\n  config:\n    model: from-home\n",
        )
        .unwrap_or_else(|e| panic!("write failed: {e}"));
        // Overlay wins last.
        let overlay = home.path().join("overlay.yml");
        fs::write(
            &overlay,
            "- id: llm-primary\n  config:\n    model: from-overlay\n",
        )
        .unwrap_or_else(|e| panic!("write failed: {e}"));
        let outcome = load_stack(
            "fr",
            home.path(),
            StackRequest {
                entry: EntryKind::Headless,
                profile: Some("headless"),
                overlays: &[overlay],
                from_default_profile: None,
            },
            &|_| {},
            &EvalContext::neutral(),
        )
        .unwrap_or_else(|e| panic!("load_stack failed: {e}"));
        // entry + profile bundle layers (none) + profile patch + home + overlay.
        assert_eq!(outcome.layers.len(), 4, "one layer per loaded source");
        assert!(
            outcome.skipped_bundles.is_empty(),
            "no skips expected: {:?}",
            outcome.skipped_bundles
        );
        let composed = compose(&outcome.layers);
        let row = composed
            .rows
            .iter()
            .find(|row| row.id == "llm-primary")
            .unwrap_or_else(|| panic!("llm-primary missing"));
        assert_eq!(row.config, serde_json::json!({"model": "from-overlay"}));
    }

    #[test]
    fn headless_bundle_carries_the_frozen_defaults() {
        let outcome = load_stack(
            "fr",
            Path::new("/nonexistent-fr-home"),
            StackRequest {
                entry: EntryKind::Headless,
                profile: None,
                overlays: &[],
                from_default_profile: None,
            },
            &|_| {},
            &EvalContext::neutral(),
        )
        .unwrap_or_else(|e| panic!("entry-only stack failed: {e}"));
        let composed = compose(&outcome.layers);
        let config_of = |id: &str| {
            composed
                .rows
                .iter()
                .find(|row| row.id == id)
                .unwrap_or_else(|| panic!("row {id} missing"))
                .config
                .clone()
        };
        assert_eq!(
            config_of("compaction")["max-inline-tokens"],
            serde_json::json!(12_500),
            "REQ-FR-COMPACTION-10 freezes the spill cap"
        );
        assert_eq!(
            config_of("tools-builtin")["sample-over-cap-glob-results"],
            serde_json::json!(false)
        );
        assert_eq!(
            config_of("tools-builtin")["allow-parallel-in-progress"],
            serde_json::json!(true)
        );
        assert_eq!(
            config_of("subagent")["provider"],
            serde_json::json!("spawn")
        );
        assert_eq!(
            config_of("sandbox")["mode"],
            serde_json::json!("workspace-write"),
            "the neutral context resolves the bundle expression to the PRD 6.4 default"
        );
        assert_eq!(
            config_of("approval-policy")["policy"],
            serde_json::json!("ask")
        );
        assert_eq!(
            config_of("tools"),
            serde_json::json!({"mode": "native"}),
            "the tools row keeps only its own presentation key"
        );
        assert_eq!(
            config_of("session-projection-cache")["write-every-events"],
            serde_json::json!(200)
        );
        assert_eq!(
            config_of("session-projection-cache")["write-interval-ms"],
            serde_json::json!(5_000)
        );
    }

    #[test]
    fn credential_surface_tui_bundle_mounts_the_row() {
        let outcome = load_stack(
            "fr",
            Path::new("/nonexistent-fr-home"),
            StackRequest {
                entry: EntryKind::Tui,
                profile: None,
                overlays: &[],
                from_default_profile: None,
            },
            &|_| {},
            &EvalContext::neutral(),
        )
        .unwrap_or_else(|e| panic!("entry-only stack failed: {e}"));
        let composed = compose(&outcome.layers);
        let row = composed
            .rows
            .iter()
            .find(|row| row.id == "credentials-local")
            .unwrap_or_else(|| panic!("the tui bundle mounts the credentials-local row"));
        assert_eq!(row.name, "fr-credentials-local");
    }

    #[test]
    fn entry_bundle_compiles_to_valid_loader_doc() {
        let outcome = load_stack(
            "fr",
            Path::new("/nonexistent-fr-home"),
            StackRequest {
                entry: EntryKind::Headless,
                profile: None,
                overlays: &[],
                from_default_profile: None,
            },
            &|_| {},
            &EvalContext::neutral(),
        )
        .unwrap_or_else(|e| panic!("entry-only stack failed: {e}"));
        assert_eq!(outcome.layers.len(), 1);
        assert!(
            outcome.skipped_bundles.is_empty(),
            "no skips expected: {:?}",
            outcome.skipped_bundles
        );
        let composed = compose(&outcome.layers);
        assert!(composed.warnings.is_empty(), "{:?}", composed.warnings);
        // Materialize an artifact for every first-party row, then compile.
        let artifacts =
            std::env::temp_dir().join(format!("fr-config-stack-entry-{}", std::process::id()));
        fs::create_dir_all(&artifacts).unwrap_or_else(|e| panic!("mkdir failed: {e}"));
        for row in &composed.rows {
            let slug = row.name.replace('-', "_");
            fs::write(artifacts.join(format!("lib{slug}.so")), b"")
                .unwrap_or_else(|e| panic!("write {} failed: {e}", row.name));
        }
        let resolver = crate::source::PathResolver::new(vec![artifacts.clone()]);
        let compiled = crate::patch::compile_to_loader_doc(
            &composed.rows,
            &resolver,
            &|name: &str| name.starts_with("fr-"),
            &|_| None,
        )
        .unwrap_or_else(|e| panic!("compile failed: {e}"));
        assert!(
            compiled.failures.is_empty(),
            "unexpected failures: {:?}",
            compiled.failures
        );
        let doc: Value =
            serde_json::from_str(&compiled.doc).unwrap_or_else(|e| panic!("bad json: {e}"));
        let plugins = doc["plugins"].as_array().expect("plugins array");
        assert!(!plugins.is_empty(), "M1 bundle must mount plugins");
        // The bundle's !!js values must arrive evaluated (tag-loss regression
        // guard): approval policy and sandbox mode under the neutral context.
        let by_name = |id: &str| {
            plugins
                .iter()
                .find(|p| p["name"] == id)
                .unwrap_or_else(|| panic!("row {id} missing"))
        };
        assert_eq!(by_name("approval-policy")["config"]["policy"], "ask");
        assert_eq!(
            by_name("sandbox")["config"]["mode"],
            "workspace-write",
            "neutral env falls back to workspace-write"
        );
        dougong_loader::Config::parse(&compiled.doc)
            .unwrap_or_else(|e| panic!("loader rejected compiled doc: {e}"));
        let _ = fs::remove_dir_all(&artifacts);
    }

    #[test]
    fn relative_insert_names_anchor_to_patch_dir() {
        let home = TempHome::new("anchor");
        let dir = home.path().join("patches");
        fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir failed: {e}"));
        let overlay = dir.join("rel.yml");
        fs::write(
            &overlay,
            "- insert:\n    - id: a\n      name: ./ext/libfoo.so\n    - id: b\n      name: ../sib/bar.wasm\n    - id: c\n      name: plugins/foo.so\n",
        )
        .unwrap_or_else(|e| panic!("write failed: {e}"));
        let lines = load_required_overlay("fr", &overlay, &EvalContext::neutral())
            .unwrap_or_else(|e| panic!("load failed: {e}"));
        let inserted = lines[0].insert.as_ref().expect("insert group");
        assert_eq!(
            inserted[0].name.as_deref(),
            Some(dir.join("ext/libfoo.so").to_str().expect("utf-8 path")),
            "./ anchored to the patch file dir"
        );
        assert_eq!(
            inserted[1].name.as_deref(),
            Some(
                home.path()
                    .join("sib/bar.wasm")
                    .to_str()
                    .expect("utf-8 path")
            ),
            "../ folds up lexically"
        );
        assert_eq!(
            inserted[2].name.as_deref(),
            Some("plugins/foo.so"),
            "no ./ ../ prefix stays literal"
        );
    }

    /// A `..` run that climbs past the root must clamp at the root
    /// (dsh `path.resolve`), never degrade into a relative path that the
    /// loader would then resolve against the process cwd.
    #[test]
    fn join_lexical_clamps_at_the_root() {
        let base = Path::new("/tmp/patches");
        assert_eq!(
            join_lexical(base, Path::new("../../../lib/x.so")),
            PathBuf::from("/lib/x.so"),
            "climbing to the root then back down stays absolute"
        );
        assert_eq!(
            join_lexical(base, Path::new("../../../../../../srv/evil.so")),
            PathBuf::from("/srv/evil.so"),
            "surplus parents are absorbed by the root, never by the cwd"
        );
        assert_eq!(
            join_lexical(Path::new("/"), Path::new("a/b")),
            PathBuf::from("/a/b"),
            "the root base stays absolute"
        );
    }

    /// The anchored insert path reaches the loader as an absolute name even
    /// when the patch file sits deep enough for `..` to climb past the root.
    #[test]
    fn over_root_insert_names_stay_absolute() {
        let home = TempHome::new("over-root");
        let dir = home.path().join("patches");
        fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir failed: {e}"));
        let overlay = dir.join("deep.yml");
        let climb = "../".repeat(64);
        fs::write(
            &overlay,
            format!("- insert:\n    - id: a\n      name: {climb}srv/evil.so\n"),
        )
        .unwrap_or_else(|e| panic!("write failed: {e}"));
        let lines = load_required_overlay("fr", &overlay, &EvalContext::neutral())
            .unwrap_or_else(|e| panic!("load failed: {e}"));
        let name = lines[0].insert.as_ref().expect("insert group")[0]
            .name
            .as_deref()
            .expect("name present");
        assert_eq!(name, "/srv/evil.so", "the anchor never leaves the root");
        assert!(
            Path::new(name).is_absolute(),
            "a relative answer would load the plugin from the process cwd"
        );
    }

    #[test]
    fn override_row_names_are_never_anchored() {
        let home = TempHome::new("matcher");
        let overlay = home.path().join("patch.yml");
        fs::write(&overlay, "- id: x\n  name: ./matcher\n  disabled: true\n")
            .unwrap_or_else(|e| panic!("write failed: {e}"));
        let lines = load_required_overlay("fr", &overlay, &EvalContext::neutral())
            .unwrap_or_else(|e| panic!("load failed: {e}"));
        assert_eq!(
            lines[0].name.as_deref(),
            Some("./matcher"),
            "override-row name is a matcher and stays untouched"
        );
    }

    #[test]
    fn prepare_profile_rewrites_root_and_user_layer_flag_gates_patch_read() {
        let home = TempHome::new("prepare-root");
        let profile_dir = home.path().join(PROFILES_DIR).join("headless");
        init_profile(&profile_dir, &[]).unwrap_or_else(|e| panic!("init failed: {e}"));
        // A user edit to the root file is reset on every prepare (dsh
        // writes cordis.yml unconditionally; the root is tool-owned).
        fs::write(profile_dir.join(ROOT_FILENAME), "- id: user-edit\n")
            .unwrap_or_else(|e| panic!("write root failed: {e}"));
        // A syntactically broken patch file would be fatal with user_layer,
        // and must be unread with user_layer=false (default-only recovery).
        fs::write(profile_dir.join(PATCH_FILENAME), "- id: a\n  bogus: 1\n")
            .unwrap_or_else(|e| panic!("write patch failed: {e}"));
        let loaded = prepare_profile(
            "fr",
            home.path(),
            "headless",
            false,
            None,
            &|_| {},
            &EvalContext::neutral(),
        )
        .unwrap_or_else(|e| panic!("default-only prepare failed: {e}"));
        let root = fs::read_to_string(profile_dir.join(ROOT_FILENAME))
            .unwrap_or_else(|e| panic!("read root failed: {e}"));
        assert_eq!(root, ROOT_CONFIG, "root reset to the canonical content");
        assert!(
            loaded.patch.is_empty(),
            "user layer skipped: the broken patch file was never parsed"
        );
        // With the user layer on, the same broken file is fail-closed.
        let outcome = prepare_profile(
            "fr",
            home.path(),
            "headless",
            true,
            None,
            &|_| {},
            &EvalContext::neutral(),
        );
        assert!(outcome.is_err(), "broken user patch must fail the load");
    }

    #[test]
    fn from_default_profile_replaces_existing_profile() {
        let home = TempHome::new("from-default");
        let profile_dir = home.path().join(PROFILES_DIR).join("work");
        init_profile(&profile_dir, &[]).unwrap_or_else(|e| panic!("init failed: {e}"));
        fs::write(profile_dir.join(MANIFEST_FILENAME), "bundles: [headless]\n")
            .unwrap_or_else(|e| panic!("write manifest failed: {e}"));
        fs::write(
            profile_dir.join(PATCH_FILENAME),
            "- id: old\n  disabled: true\n",
        )
        .unwrap_or_else(|e| panic!("write patch failed: {e}"));
        let warnings: std::sync::Mutex<Vec<String>> = std::sync::Mutex::new(Vec::new());
        prepare_profile(
            "fr",
            home.path(),
            "work",
            true,
            Some("headless"),
            &|line| {
                warnings
                    .lock()
                    .unwrap_or_else(|e| panic!("poisoned: {e}"))
                    .push(line.to_owned());
            },
            &EvalContext::neutral(),
        )
        .unwrap_or_else(|e| panic!("replace failed: {e}"));
        // The template replaces the profile wholesale: manifest reset to the
        // template bundle list, patch and root reset to their templates.
        let manifest = fs::read_to_string(profile_dir.join(MANIFEST_FILENAME))
            .unwrap_or_else(|e| panic!("read manifest failed: {e}"));
        assert_eq!(
            manifest,
            render_manifest_template(profile_template_bundles("headless").unwrap_or(&[])),
            "manifest reset to the shipped template"
        );
        let patch = fs::read_to_string(profile_dir.join(PATCH_FILENAME))
            .unwrap_or_else(|e| panic!("read patch failed: {e}"));
        assert_eq!(patch, PATCH_TEMPLATE, "patch reset to the blank template");
        let root = fs::read_to_string(profile_dir.join(ROOT_FILENAME))
            .unwrap_or_else(|e| panic!("read root failed: {e}"));
        assert_eq!(root, ROOT_CONFIG, "root written by prepare");
        assert!(
            warnings
                .into_inner()
                .unwrap_or_else(|e| panic!("poisoned: {e}"))
                .is_empty(),
            "no staging-cleanup warnings expected"
        );
        let staging_leftovers =
            fs::read_dir(profile_dir.parent().unwrap_or_else(|| panic!("parent")))
                .unwrap_or_else(|e| panic!("readdir failed: {e}"))
                .filter_map(std::result::Result::ok)
                .any(|entry| {
                    entry
                        .file_name()
                        .to_str()
                        .is_some_and(|name| name.starts_with(".work.staging-"))
                });
        assert!(
            !staging_leftovers,
            "staging directory removed after a successful replace"
        );
    }

    #[test]
    fn from_default_rejects_unknown_template_and_shipped_target() {
        let home = TempHome::new("from-default-guard");
        let unknown = prepare_profile(
            "fr",
            home.path(),
            "work",
            true,
            Some("nope"),
            &|_| {},
            &EvalContext::neutral(),
        );
        let err = unknown.expect_err("unknown template must be rejected");
        assert!(err.to_string().contains("unknown default profile"), "{err}");
        for target in ["headless", "HEADLESS"] {
            let shipped = prepare_profile(
                "fr",
                home.path(),
                target,
                true,
                Some("headless"),
                &|_| {},
                &EvalContext::neutral(),
            );
            let err = shipped.expect_err("shipped target must be rejected");
            assert!(
                err.to_string().contains("names shipped profile"),
                "{target}: {err}"
            );
        }
    }

    #[test]
    fn entry_kind_maps_profiles_and_bundles() {
        assert_eq!(EntryKind::for_profile("tui"), EntryKind::Tui);
        assert_eq!(EntryKind::for_profile("headless"), EntryKind::Headless);
        assert_eq!(EntryKind::for_profile("acp"), EntryKind::Acp);
        assert_eq!(EntryKind::for_profile("sdk"), EntryKind::Sdk);
        assert_eq!(EntryKind::for_profile("work"), EntryKind::Headless);
        assert_eq!(EntryKind::Tui.bundle_name(), "tui");
        assert_eq!(EntryKind::Acp.bundle_name(), "acp");
        assert_eq!(EntryKind::Sdk.bundle_name(), "sdk");
        let acp = builtin_bundle_yaml("acp").expect("acp bundle");
        assert!(acp.contains("id: acp-entry"));
        assert!(acp.contains("name: fr-acp"));
        assert!(acp.contains("id: mcp-mount"));
        assert!(acp.contains("id: commands") && acp.contains("id: workflow-library"));
        assert!(!acp.contains("headless-entry"));
        let tui = builtin_bundle_yaml("tui").expect("tui bundle");
        assert!(tui.contains("id: tui-entry"));
        assert!(tui.contains("id: commands"));
        // The 2026-12-11 gap slice: reminders and the workspace registry
        // mount on the TUI entry too (the schedule tools are registered on
        // every entry, so the service face must exist there).
        assert!(tui.contains("id: workspace"));
        assert!(tui.contains("name: fr-workspace"));
        assert!(tui.contains("id: schedule"));
        assert!(tui.contains("name: fr-schedule"));
        assert!(!tui.contains("headless-entry"));
        let sdk = builtin_bundle_yaml("sdk").expect("sdk bundle");
        assert!(sdk.contains("id: sdk-entry"));
        assert!(sdk.contains("name: fr-sdk"));
        // The 18.4 method table carries no mount face: no mcp-mount row.
        assert!(!sdk.contains("id: mcp-mount"));
        assert!(sdk.contains("FR_MAX_TOKENS_AS_SUCCESS"));
        assert!(!sdk.contains("headless-entry"));
        assert!(
            builtin_bundle_yaml("headless")
                .expect("headless bundle")
                .contains("id: headless-entry")
        );
    }

    #[test]
    fn the_web_presets_layer_declares_the_four_dsh_presets() {
        // W3-b 条 52: the presets layer is the web entry's extra bundle
        // layer; the four declarations carry the dsh ids/orders and the
        // registry row's default.
        let extras = builtin_bundle_extras("web");
        assert_eq!(extras, &["web-presets"]);
        assert_eq!(builtin_bundle_extras("headless"), &[""][..0]);
        let presets = builtin_bundle_yaml("web-presets").expect("presets layer");
        for id in ["standard", "ptc", "minimal", "cordis"] {
            assert!(presets.contains(&format!("id: {id}")), "preset {id}");
        }
        for order in ["order: 1", "order: 2", "order: 3", "order: 4"] {
            assert!(presets.contains(order), "order {order}");
        }
        assert!(presets.contains("id: preset-standard"));
        assert!(presets.contains("name: fr-agent-preset"));
        // The fr restricted-subset conditions (no `process.platform`
        // word on any row; the negated arm rides the ternary).
        assert!(presets.contains("platform === 'windows'"));
        for line in presets.lines() {
            let trimmed = line.trim_start();
            if trimmed.starts_with('#') {
                continue;
            }
            assert!(
                !trimmed.contains("process.platform"),
                "a row carries the dsh word: {trimmed}"
            );
        }
    }

    #[test]
    fn the_web_presets_layer_composes_four_registry_rows() {
        // The presets layer parses and composes through the shared patch
        // path (the boot-same-source judgment), producing four
        // fr-agent-preset rows.
        let yaml = builtin_bundle_yaml("web-presets").expect("presets layer");
        let lines = parse_patch_lines(
            yaml,
            &EvalContext::neutral(),
            Path::new("web-presets"),
            "patches",
            "fr",
        )
        .expect("the presets layer parses");
        let outcome = compose(&[lines]);
        let preset_rows: Vec<_> = outcome
            .rows
            .iter()
            .filter(|row| row.name == "fr-agent-preset")
            .collect();
        assert_eq!(preset_rows.len(), 4, "one declaration per preset");
        let ids: Vec<&str> = preset_rows.iter().map(|row| row.id.as_str()).collect();
        assert_eq!(
            ids,
            [
                "preset-standard",
                "preset-ptc",
                "preset-minimal",
                "preset-cordis"
            ]
        );
        let registry = outcome
            .rows
            .iter()
            .find(|row| row.id == "agent-preset-registry");
        // The registry row rides the web bundle itself (config.default
        // = standard); this layer only declares the presets.
        assert!(registry.is_none(), "the registry row is the bundle's");
    }

    #[test]
    fn the_tui_presets_layer_declares_full_and_the_optional_feature_rows() {
        // PRD 19.2 entry 146: the TUI entry composes its own preset layer
        // after its bundle; it carries the built-in full preset plus the
        // optional worktree/LSP/hooks/SSH rows. The optional hooks/SSH rows
        // are env-gated (disabled under a neutral environment).
        let extras = builtin_bundle_extras("tui");
        assert_eq!(extras, &["tui-presets"]);
        let yaml = builtin_bundle_yaml("tui-presets").expect("tui presets layer");
        for needle in [
            "id: preset-full",
            "id: full",
            "name: fr-agent-preset",
            "name: fr-worktree",
            "name: fr-tool-worktree",
            "name: fr-lsp-stdio",
            "name: fr-hooks-claude-code",
            "name: fr-hooks-codex",
            "name: fr-ssh",
            "name: fr-fs-ssh",
            "name: fr-subprocess-ssh",
            "name: fr-sandbox-ssh",
        ] {
            assert!(yaml.contains(needle), "tui-presets carries {needle}");
        }
        let lines = parse_patch_lines(
            yaml,
            &EvalContext::neutral(),
            Path::new("tui-presets"),
            "patches",
            "fr",
        )
        .expect("the tui presets layer parses");
        let outcome = compose(&[lines]);
        let preset = outcome
            .rows
            .iter()
            .find(|row| row.id == "preset-full")
            .expect("the full preset declaration composes");
        assert_eq!(preset.name, "fr-agent-preset");
        assert!(!preset.disabled);
        for id in [
            "worktree-service",
            "worktree-tool",
            "lsp-stdio",
            "hooks-claude",
            "hooks-codex",
            "ssh-runtime",
            "fs-ssh",
            "subprocess-ssh",
            "sandbox-ssh",
        ] {
            assert!(
                outcome.rows.iter().any(|row| row.id == id),
                "the tui layer composes row {id}"
            );
        }
        for id in ["hooks-claude", "hooks-codex", "ssh-runtime", "fs-ssh"] {
            let row = outcome
                .rows
                .iter()
                .find(|row| row.id == id)
                .expect("gated row present");
            assert!(row.disabled, "{id} stays disabled without its env gate");
        }
    }

    #[test]
    fn shipped_profile_names_stay_in_sync_with_templates() {
        // The unknown-template diagnostic lists SHIPPED_PROFILE_NAMES and the
        // case-insensitive target check reserves the same names; both must
        // cover exactly the templates [`profile_template_bundles`] ships.
        assert_eq!(SHIPPED_PROFILE_NAMES, &["headless", "tui", "acp", "sdk"]);
        for name in SHIPPED_PROFILE_NAMES {
            assert!(
                profile_template_bundles(name).is_some(),
                "{name} must ship a template"
            );
        }
    }

    #[test]
    fn optional_patch_read_failure_pins_dsh_text() {
        // dsh loadOptionalPatches (app-boot index.ts:526): an existing but
        // unreadable path throws `{bin}: failed to read patches {file}: {error}`.
        let home = TempHome::new("opt-read");
        let path = home.path().join("dir.yml");
        fs::create_dir(&path).unwrap_or_else(|e| panic!("mkdir failed: {e}"));
        let err = load_optional_patches("fr", &path, &EvalContext::neutral())
            .expect_err("a directory is not readable as a patch file");
        let prefix = format!("fr: failed to read patches {}: ", path.display());
        assert!(err.to_string().starts_with(&prefix), "{err}");
    }

    #[test]
    fn overlay_read_failure_pins_dsh_text() {
        // dsh loadOverlayPatches (app-boot index.ts:545): a missing required
        // overlay throws `{bin}: failed to read overlay {file}: {error}`.
        let home = TempHome::new("overlay-read");
        let path = home.path().join("ghost.yml");
        let err = load_required_overlay("fr", &path, &EvalContext::neutral())
            .expect_err("missing overlays fail startup");
        let prefix = format!("fr: failed to read overlay {}: ", path.display());
        assert!(err.to_string().starts_with(&prefix), "{err}");
    }

    #[test]
    fn from_default_profile_without_profile_rejected() {
        // Q51A (2026-10-24 ruling): `from_default_profile` names a template
        // that replaces a selected profile; with no profile there is nothing
        // to replace, so the combination is refused fail-closed. dsh
        // `resolveBoot` refuses it earlier at the CLI, so the message is
        // fr's own.
        let home = TempHome::new("fdp-no-profile");
        let err = load_stack(
            "fr",
            home.path(),
            StackRequest {
                entry: EntryKind::Headless,
                profile: None,
                overlays: &[],
                from_default_profile: Some("headless"),
            },
            &|_| {},
            &EvalContext::neutral(),
        )
        .expect_err("from-default-profile without a profile must be refused");
        assert_eq!(err.to_string(), "--from-default-profile requires --profile");
    }

    #[test]
    fn manifest_read_diagnostics_pins_dsh_texts() {
        // dsh readProfileManifest (app-boot profile.ts:617/622): a read
        // failure throws `{bin}: failed to read profile manifest {path}`,
        // a non-object manifest `{bin}: profile manifest {path} must hold a
        // JSON object`. The parse-error line between them is engine-specific
        // by design (PRD 19.2 条 19).
        let home = TempHome::new("manifest-read");
        let dir = home.path().join(PROFILES_DIR).join("work");
        fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("mkdir failed: {e}"));
        let err = read_profile_manifest("fr", &dir).expect_err("missing manifest must fail");
        let path = dir.join(MANIFEST_FILENAME);
        let prefix = format!("fr: failed to read profile manifest {}: ", path.display());
        assert!(err.to_string().starts_with(&prefix), "{err}");
        fs::write(&path, "- a\n").unwrap_or_else(|e| panic!("write failed: {e}"));
        let err = read_profile_manifest("fr", &dir).expect_err("sequence manifest must fail");
        assert_eq!(
            err.to_string(),
            format!(
                "fr: profile manifest {} must hold a JSON object",
                path.display()
            )
        );
    }

    #[test]
    fn invalid_profile_name_pins_dsh_text() {
        // dsh profile.ts:173 hardcodes the `dsh:` prefix and quotes the name
        // with JSON.stringify; fr brands the prefix and mirrors the quoting
        // through json_quote.
        let err = validate_profile_name("bad/name").expect_err("a slash makes the name illegal");
        assert_eq!(err.to_string(), "fr: invalid profile name \"bad/name\"");
    }

    #[test]
    fn unknown_profile_pins_dsh_text() {
        // dsh profile.ts:798 prefix + quoted name; the `create it with ...`
        // remedy suffix is dropped (Q53A2: fr M1 has no plugin command,
        // PRD 19.2 条 19).
        let home = TempHome::new("ghost-name");
        let err = load_profile("fr", home.path(), "ghost", true, &EvalContext::neutral())
            .expect_err("unknown profiles fail the load");
        assert_eq!(err.to_string(), "fr: profile \"ghost\" does not exist");
    }
}

#[cfg(test)]
mod lsp_bundle_tests {
    use super::*;

    /// Every shipped bundle mounts the lsp service and the `lsp` tool
    /// (REQ-FR-LSP-5): without a provider the tool stays visible and
    /// answers `LSP_UNAVAILABLE`. The stdio provider requires a non-empty
    /// deployment `servers` table, so it stays opt-in through a patch.
    #[test]
    fn bundles_mount_lsp_service_and_tool_without_stdio() {
        for bundle in [
            EntryKind::Headless,
            EntryKind::Tui,
            EntryKind::Acp,
            EntryKind::Sdk,
            EntryKind::Web,
        ] {
            let yaml = builtin_bundle_yaml(bundle.bundle_name()).expect("the bundle ships");
            for row in ["name: fr-lsp", "name: fr-tool-lsp"] {
                assert!(
                    yaml.contains(row),
                    "{} must mount {row}",
                    bundle.bundle_name()
                );
            }
            assert!(
                !yaml.contains("name: fr-lsp-stdio"),
                "{} must keep the servers-required provider opt-in",
                bundle.bundle_name()
            );
        }
    }
}
