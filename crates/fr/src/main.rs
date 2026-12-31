//! Fly Rafter host binary (`fr`).
//!
//! This slice lands the dump CLI surface (PRD 23 decision 27, Q30B): the
//! `dump-config` / `dump-config-schema` subcommands plus the root invocation
//! face. Argument semantics mirror dsh `apps/cli/src/args.ts` verbatim where
//! a dsh counterpart exists; the assembler, event pump, and entry dispatch
//! arrive with the full M1 host slice (PRD 20 Phase 18).

#![deny(unsafe_code)]

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;

mod sessions_cli;
mod tui_redirect;

use fr_config::dump::collect_config_schema;
use fr_config::{
    DumpLayer, EntryKind, EvalContext, LoadedProfile, ROOT_FILENAME, collect_dump_layers,
    prepare_profile, render_dump, schema_lookup,
};

const USAGE: &str = "Usage:\n  fr --profile <name> [app args...]                  boot the entry composition selected by <name> (headless, tui, acp, sdk, sdk-preset or web)\n  fr <profile> [app args...]                         profile shorthand (dsh args.ts:205-208 twin)\n  fr dump-config [--profile <name>] [--from-default-profile <name>] [--patch <path>]... [--default-only]\n  fr dump-config-schema [--profile <name>] [--from-default-profile <name>] [--patch <path>]...\n  fr sessions export <session-id> [--out <path>]      write one stored session's canonical JSONL\n  fr sessions import <path>                          import one canonical JSONL file (source retained)\n  fr -V, --version    output the version number\n  fr -h, --help       show this help";

fn main() -> ExitCode {
    fr_config::process::install_process_snapshot();
    tune_glibc_malloc();
    spawn_plugin_code_evictor();
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let Some(mode) = argv.first() else {
        return usage_error();
    };
    match mode.as_str() {
        "dump-config" => run_dump(&argv[1..], false),
        "dump-config-schema" => run_dump(&argv[1..], true),
        "sessions" => sessions_cli::run(&argv[1..]),
        "-V" | "--version" => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            ExitCode::SUCCESS
        }
        "-h" | "--help" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        _ => run_boot(&argv),
    }
}

/// The boot dispatch (the dsh launcher twin): the launcher owns the
/// global flags before the first app token; a first token that does not
/// start with `-` is the dsh profile shorthand (dsh args.ts:205-208 twin:
/// expand `fr headless ...` to `--profile headless ...`); everything the
/// parser does not own belongs to the app verbatim (dsh args.ts:8-10 head
/// comment).
/// Tunes the glibc allocator before any thread spawns.
///
/// The host runs a multi-threaded runtime, kernel workers, and dylib lanes;
/// the session read/adoption path allocates several multi-megabyte event
/// trees in bursts, and each thread's arena otherwise retains its freed
/// pages. One arena cut a 432KB-session adoption from 167MB to 85MB RSS
/// (same run, same CPU).
///
/// The arena cap alone still left the plugin bridge's 16MiB reply buffers
/// (dougong's ABI ceiling) in that arena: after a turn they sat there as
/// free spans, so `malloc_trim` could not return them and the TUI held
/// ~204MB RSS. Pinning the mmap threshold at 1MiB routes every large block
/// through mmap, which the kernel reclaims on free; the same two-file turn
/// peaked at ~108MB instead (measured 2026-12-03, 120x40 TUI, release
/// build). `MALLOC_ARENA_MAX` / `MALLOC_MMAP_THRESHOLD_` stay
/// authoritative when set.
#[cfg(all(target_os = "linux", target_env = "gnu"))]
#[expect(
    unsafe_code,
    reason = "glibc exposes both knobs only through mallopt; the calls take two \
              integers and run before any thread spawns"
)]
fn tune_glibc_malloc() {
    // SAFETY: `mallopt` is a process-wide allocator tunable with integer
    // arguments only; calling it before the first thread spawns cannot race
    // another allocator user.
    unsafe {
        if std::env::var_os("MALLOC_ARENA_MAX").is_none() {
            libc::mallopt(libc::M_ARENA_MAX, 1);
        }
        if std::env::var_os("MALLOC_MMAP_THRESHOLD_").is_none() {
            libc::mallopt(libc::M_MMAP_THRESHOLD, 1024 * 1024);
        }
    }
}

/// Non-glibc targets keep the platform allocator defaults.
#[cfg(not(all(target_os = "linux", target_env = "gnu")))]
const fn tune_glibc_malloc() {}

/// Drops the loaded plugin cdylibs' clean executable pages after boot.
///
/// The TUI profile maps dozens of plugin libraries; their text stays
/// resident for the process lifetime even though one session exercises only
/// a fraction. `madvise(MADV_DONTNEED)` on the `r-xp` mappings discards the
/// clean file-backed pages; the next call re-reads them from the page cache.
/// Measured on the glibc TUI build: idle RSS 74.5MB -> 29.9MB right after
/// eviction, with the hot set faulting back during a turn. Linux-only: the
/// mapping list comes from `/proc/self/maps`, and both glibc and musl
/// libc.so export `madvise`; other OSes keep the no-op arm (macOS has no
/// `/proc/self/maps` and would need a Mach VM region walk). Only `r-xp`
/// mappings of `libfr_*.so` files are touched: `r--p` pages can carry
/// relocated pointers (`.data.rel.ro`) and discarding them corrupts the
/// image (a probe that evicted those crashed).
///
/// The two-second delay lets assembly finish and the first frame paint; the
/// thread is a daemon, so short-lived entry points exit without waiting.
#[cfg(target_os = "linux")]
fn spawn_plugin_code_evictor() {
    let _ = std::thread::Builder::new()
        .name("fr-code-evict".to_owned())
        .spawn(|| {
            let _outcome = fr_timeout::WaitToken::new().wait_for(std::time::Duration::from_secs(2));
            evict_plugin_code();
        });
}

/// Non-Linux targets have no `/proc/self/maps` mapping list for this pass.
#[cfg(not(target_os = "linux"))]
const fn spawn_plugin_code_evictor() {}

/// Evicts every `libfr_*.so` executable mapping's clean pages.
#[cfg(target_os = "linux")]
#[expect(
    unsafe_code,
    reason = "page eviction is only reachable through madvise; the call takes a \
              mapping range that came from /proc/self/maps"
)]
fn evict_plugin_code() {
    let Ok(maps) = fr_fs_util::read_to_string_bounded(
        "/proc/self/maps",
        fr_fs_util::CONFIG_LIMIT,
        "runtime inspection read",
    ) else {
        return;
    };
    for line in maps.lines() {
        let fields: Vec<&str> = line.split_whitespace().collect();
        let [range, perms, ..] = fields.as_slice() else {
            continue;
        };
        if !perms.starts_with("r-x") || !line.contains("/libfr_") {
            continue;
        }
        let Some((start, end)) = range.split_once('-') else {
            continue;
        };
        let (Ok(start), Ok(end)) = (u64::from_str_radix(start, 16), u64::from_str_radix(end, 16))
        else {
            continue;
        };
        let (Ok(start), Ok(end)) = (usize::try_from(start), usize::try_from(end)) else {
            continue;
        };
        let len = end.saturating_sub(start);
        if len == 0 {
            continue;
        }
        // SAFETY: `range` names a mapped executable region of this process;
        // MADV_DONTNEED only drops clean file-backed pages, which fault back
        // from the unchanged file. The address stays inside the mapping.
        unsafe {
            libc::madvise(start as *mut libc::c_void, len, libc::MADV_DONTNEED);
        }
    }
}

fn run_boot(argv: &[String]) -> ExitCode {
    let expanded: Vec<String> = match argv.first().map(String::as_str) {
        Some(first) if !first.starts_with('-') => {
            let mut expanded = vec!["--profile".to_owned()];
            expanded.extend(argv.iter().cloned());
            expanded
        }
        _ => argv.to_vec(),
    };
    let mut profile: Option<String> = None;
    let mut from_default_profile: Option<String> = None;
    let mut patches: Vec<std::path::PathBuf> = Vec::new();
    let mut app: Vec<String> = Vec::new();
    let mut index = 0;
    while index < expanded.len() {
        let (flag, inline) = match expanded[index].split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (expanded[index].as_str(), None),
        };
        match flag {
            "--profile" => {
                if profile.is_some() {
                    return boot_usage_error();
                }
                let Ok(value) = option_value(
                    inline,
                    &expanded,
                    &mut index,
                    "error: option '--profile <name>' argument missing",
                ) else {
                    return boot_usage_error();
                };
                if value.is_empty() {
                    return boot_usage_error();
                }
                profile = Some(value);
            }
            "--from-default-profile" => {
                let Ok(value) = option_value(
                    inline,
                    &expanded,
                    &mut index,
                    "error: option '--from-default-profile <name>' argument missing",
                ) else {
                    return boot_usage_error();
                };
                from_default_profile = Some(value);
            }
            "--patch" => {
                let Ok(value) = option_value(
                    inline,
                    &expanded,
                    &mut index,
                    "error: option '--patch <path>' argument missing",
                ) else {
                    return boot_usage_error();
                };
                patches.push(std::path::PathBuf::from(value));
            }
            "-V" | "--version" if inline.is_none() => {
                println!("{}", env!("CARGO_PKG_VERSION"));
                return ExitCode::SUCCESS;
            }
            _ => {
                app.extend_from_slice(&expanded[index..]);
                break;
            }
        }
        index += 1;
    }
    let Some(profile) = profile else {
        return boot_usage_error();
    };
    let mut invocation = fr::assembly::BootInvocation::new(profile, from_default_profile, patches);
    invocation.set_app_argv(app);
    run_boot_invocation(&invocation)
}

fn boot_usage_error() -> ExitCode {
    eprintln!("error: --profile <name> is required");
    ExitCode::from(1)
}

/// Worker count for the host multi-thread runtime: the host CPU count, with
/// the kernel contract's two-worker floor as the fallback when the platform
/// cannot report parallelism.
fn runtime_worker_threads() -> usize {
    const MIN_MULTI_THREAD_WORKERS: usize = 2;
    std::thread::available_parallelism()
        .map_or(MIN_MULTI_THREAD_WORKERS, std::num::NonZeroUsize::get)
}

/// Drives the boot chain on the current-thread runtime and maps the
/// outcome to the process exit code.
fn run_boot_invocation(invocation: &fr::assembly::BootInvocation) -> ExitCode {
    let Ok(home) = fr_config::resolve_home(None) else {
        eprintln!("fr: cannot resolve the fr home");
        return ExitCode::from(1);
    };
    // The layered environment (dsh `loadLayeredEnv`): both `.env` layers
    // validate before either materializes; the frozen snapshot feeds the
    // credentials-local injection. This runs at the single-threaded boot
    // point, before the runtime and every plugin thread exist.
    let Ok(cwd) = std::env::current_dir() else {
        eprintln!("fr: cannot resolve the current directory");
        return ExitCode::from(1);
    };
    let environment = match fr_config::load_layered_env_into(
        "fr",
        &cwd,
        &home,
        &|message| eprintln!("{message}"),
        &mut ProcessSink,
    ) {
        Ok(environment) => environment,
        Err(error) => {
            // The config errors carry their own full `${bin}: ` prefix
            // (dsh throws carry the whole line), so printing bare avoids
            // the doubled `fr: fr: ` (foundation.md item 13 — the same
            // convention run_dump already uses).
            eprintln!("{error}");
            return ExitCode::from(1);
        }
    };
    // The profile facts every plugin reads (the launcher owns the profile;
    // the layered `.env` load above may have supplied stale or absent
    // values). `set_var` is sound here: the runtime and every plugin thread
    // start below.
    let mut profile_sink = ProcessSink;
    for (name, value) in fr::assembly::profile_environment(invocation.profile(), &home) {
        fr_config::EnvSink::set(&mut profile_sink, name, &value);
    }
    // Early terminal ownership for the TUI entry: plugin activation runs
    // before the entry shell takes over, and it starts the spill sweep
    // thread and MCP stdio children whose stderr would otherwise keep the
    // original terminal descriptor. Capture the render descriptor and
    // redirect fd 2 before the runtime or any plugin exists; the entry
    // plugin adopts the captured descriptor through the environment.
    let mut tui_capture = if EntryKind::for_profile(invocation.profile()) == EntryKind::Tui {
        let capture = tui_redirect::capture(&home).ok();
        if let Some(capture) = capture.as_ref()
            && let Some(fd) = capture.render_fd()
        {
            let path = capture.path().display().to_string();
            fr_config::EnvSink::set(
                &mut profile_sink,
                tui_redirect::RENDER_FD_ENV,
                &fd.to_string(),
            );
            fr_config::EnvSink::set(&mut profile_sink, tui_redirect::DIAGNOSTICS_LOG_ENV, &path);
        }
        capture
    } else {
        None
    };
    // The multi-thread runtime is the dougong fail-closed contract's
    // sanctioned host shape: kernel fibers run as runtime tasks, and a
    // blocking drive on one worker is serviced by the others (a
    // current-thread runtime's only thread starving the driver is the
    // 2026-11-11 deadlock the kernel now refuses outright).
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(runtime_worker_threads())
        .enable_all()
        .build();
    let Ok(runtime) = runtime else {
        if let Some(capture) = tui_capture.as_mut() {
            capture.restore();
        }
        eprintln!("fr: cannot build the boot runtime");
        return ExitCode::from(1);
    };
    // The TUI boot's single-line status (the 2026-12-27 startup finding):
    // a join that outlives its grace refreshes one line on the preserved
    // terminal instead of leaving it blank; every other entry stays
    // silent. A status face that cannot be built is named on fd 2 — the
    // TUI diagnostics log by now — so a missing line is never unexplained.
    let progress: Option<fr::boot_progress::BootProgressHandle> = match tui_capture
        .as_ref()
        .map(tui_redirect::TuiCapture::boot_status)
    {
        Some(Ok(status)) => {
            Some(std::sync::Arc::new(status) as fr::boot_progress::BootProgressHandle)
        }
        Some(Err(reason)) => {
            eprintln!("fr: TUI boot status unavailable: {reason}");
            None
        }
        None => None,
    };
    let outcome = runtime.block_on(async {
        fr::assembly::boot_and_serve_observed(invocation, &home, &environment, progress).await
    });
    // Restore the invoking shell's stderr before any fatal report so boot
    // errors remain visible outside the diagnostics log.
    if let Some(capture) = tui_capture.as_mut() {
        capture.restore();
    }
    match outcome {
        Ok(running) => ExitCode::from(u8::try_from(running.exit_code()).unwrap_or(1)),
        Err(fatal) => {
            if let Ok(home) = fr_config::resolve_home(None) {
                fr::diagnostics::report(&fatal, &home, invocation.profile());
            } else {
                eprintln!("{}", fatal.summary);
            }
            ExitCode::from(1)
        }
    }
}

/// The production environment sink: materializes accepted `.env` values
/// into the process environment (dsh's `process.env` write).
struct ProcessSink;

impl fr_config::EnvSink for ProcessSink {
    fn inherited(&self) -> std::collections::BTreeMap<String, String> {
        std::env::vars().collect()
    }

    fn is_set(&self, name: &str) -> bool {
        std::env::var_os(name).is_some()
    }

    // The one justified exception to the crate's unsafe ban (deny, not
    // forbid, for this): `set_var` is unsafe only because concurrent
    // environment reads could observe a torn state, and the sink runs at
    // the single-threaded boot point before any thread exists.
    #[allow(
        unsafe_code,
        reason = "set_var is unsafe only against concurrent environment readers; the sink runs at the single-threaded boot point"
    )]
    fn set(&mut self, name: &str, value: &str) {
        // SAFETY: the sink runs at the single-threaded boot point in
        // `run_boot_invocation`, before the runtime and every plugin
        // thread exist.
        unsafe { std::env::set_var(name, value) }
    }
}

fn usage_error() -> ExitCode {
    eprintln!("error: expected a mode (dump-config | dump-config-schema)");
    eprintln!("{USAGE}");
    ExitCode::from(1)
}

/// One resolved dump invocation (the fr shape of dsh's
/// `DumpConfigInvocation` / `DumpConfigSchemaInvocation`).
struct DumpInvocation {
    profile: String,
    from_default_profile: Option<String>,
    default_only: bool,
    patches: Vec<PathBuf>,
}

/// A parse result that resolves without an invocation: dsh's launcher owns
/// `-V`/`--version` anywhere before the first app token (commander fires the
/// version during parse), and intercepts `-h`/`--help` for its own help when
/// no `--profile` was given (args.ts action, before the profile-required
/// error).
enum ParseOutcome {
    Dump(DumpInvocation),
    Version,
    Help,
}

/// Value of an option: the inline `=value` part, else the next argv entry;
/// an option at the end of argv is missing its value entirely. The missing
/// message is commander's own wording (`error: option '<flags>' argument
/// missing`); the empty-value wording is dsh `resolveBoot`'s and stays with
/// the caller.
fn option_value(
    inline: Option<String>,
    argv: &[String],
    index: &mut usize,
    missing: &str,
) -> Result<String, String> {
    if let Some(value) = inline {
        return Ok(value);
    }
    *index += 1;
    argv.get(*index).cloned().ok_or_else(|| missing.to_owned())
}

/// Parses dump subcommand arguments with the dsh launcher's split semantics:
/// the first token the parser does not own starts the inner arguments, and
/// everything from there on belongs to the booted app verbatim (including
/// its own flags and `-h` once a profile is named).
fn parse_dump_args(argv: &[String], schema_mode: bool) -> Result<ParseOutcome, String> {
    let mut profile: Option<String> = None;
    let mut from_default_profile: Option<String> = None;
    let mut default_only = false;
    let mut patches: Vec<PathBuf> = Vec::new();
    let mut inner: Vec<String> = Vec::new();
    let mut index = 0;
    while index < argv.len() {
        let (flag, inline) = match argv[index].split_once('=') {
            Some((name, value)) => (name, Some(value.to_owned())),
            None => (argv[index].as_str(), None),
        };
        match flag {
            "--profile" => {
                if profile.is_some() {
                    return Err("error: select a profile only once".to_owned());
                }
                profile = Some(option_value(
                    inline,
                    argv,
                    &mut index,
                    "error: option '--profile <name>' argument missing",
                )?);
            }
            "--from-default-profile" => {
                from_default_profile = Some(option_value(
                    inline,
                    argv,
                    &mut index,
                    "error: option '--from-default-profile <name>' argument missing",
                )?);
            }
            "--patch" => {
                let value = option_value(
                    inline,
                    argv,
                    &mut index,
                    "error: option '--patch <path>' argument missing",
                )?;
                patches.push(PathBuf::from(value));
            }
            "--default-only" if !schema_mode && inline.is_none() => default_only = true,
            "-V" | "--version" if inline.is_none() => return Ok(ParseOutcome::Version),
            "--" if inline.is_none() => {
                // Commander's end-of-options literal: the marker itself is
                // consumed, everything after belongs to the booted app
                // (command.js parseOptions `arg === '--'`).
                inner.extend_from_slice(&argv[index + 1..]);
                break;
            }
            _ => {
                inner.extend_from_slice(&argv[index..]);
                break;
            }
        }
        index += 1;
    }
    // Validation order mirrors dsh `resolveBoot`: the profile first, then the
    // flag values, then the inner arguments, then the default-only split.
    let Some(profile) = profile else {
        if inner
            .iter()
            .any(|argument| argument == "-h" || argument == "--help")
        {
            return Ok(ParseOutcome::Help);
        }
        return Err("error: --profile <name> is required".to_owned());
    };
    if profile.is_empty() {
        return Err("error: --profile needs a name".to_owned());
    }
    if patches.iter().any(|path| path.as_os_str().is_empty()) {
        return Err("error: --patch needs a path".to_owned());
    }
    if from_default_profile.as_ref().is_some_and(String::is_empty) {
        return Err("error: --from-default-profile needs a name".to_owned());
    }
    if !inner.is_empty() {
        let listed = inner
            .iter()
            .map(|argument| {
                serde_json::to_string(argument)
                    .expect("serde_json cannot fail to serialize a string")
            })
            .collect::<Vec<_>>()
            .join(" ");
        return Err(format!(
            "error: config dumps take no app arguments, got {listed}"
        ));
    }
    if default_only && !patches.is_empty() {
        return Err(
            "error: --default-only prints the bundle layers and takes no --patch".to_owned(),
        );
    }
    Ok(ParseOutcome::Dump(DumpInvocation {
        profile,
        from_default_profile,
        default_only,
        patches,
    }))
}

fn run_dump(argv: &[String], schema_mode: bool) -> ExitCode {
    let invocation = match parse_dump_args(argv, schema_mode) {
        Ok(ParseOutcome::Dump(invocation)) => invocation,
        Ok(ParseOutcome::Version) => {
            println!("{}", env!("CARGO_PKG_VERSION"));
            return ExitCode::SUCCESS;
        }
        Ok(ParseOutcome::Help) => {
            println!("{USAGE}");
            return ExitCode::SUCCESS;
        }
        Err(message) => {
            eprintln!("{message}");
            return ExitCode::from(1);
        }
    };
    match dump(&invocation, schema_mode) {
        Ok(code) => code,
        Err(error) => {
            eprintln!("{error}");
            ExitCode::from(1)
        }
    }
}

fn dump(invocation: &DumpInvocation, schema_mode: bool) -> fr_config::error::Result<ExitCode> {
    let home = fr_config::resolve_home(None)
        .map_err(|error| fr_config::Error::Io(format!("cannot resolve the fr home: {error}")))?;
    let ctx = EvalContext::process(true);
    let warn = |message: &str| eprintln!("{message}");
    // The schema dump always assembles with the user layer; dump-config drops
    // it only for --default-only (dsh dump-config-schema.ts / profile-boot).
    let user_layer = schema_mode || !invocation.default_only;
    let loaded = prepare_profile(
        "fr",
        &home,
        &invocation.profile,
        user_layer,
        invocation.from_default_profile.as_deref(),
        &warn,
        &ctx,
    )?;
    // dsh `prepareProfile` reports skipped bundles on every dump path
    // (profile-boot.ts:197, profile.ts:118-123); the composition itself never
    // is.
    for bundle in &loaded.skipped_bundles {
        eprintln!(
            "fr: skipping profile bundle {}: {}",
            serde_json::to_string(bundle.name.as_str())
                .expect("serde_json cannot fail to serialize a string"),
            bundle.reason
        );
    }
    // The profile name selects the entry bundle (decision 27; Q1A): the tui
    // profile dumps the tui bundle, every other name the headless one.
    let layers = collect_dump_layers(
        &home,
        EntryKind::for_profile(&invocation.profile),
        &loaded,
        invocation.default_only,
        &invocation.patches,
        "fr",
    )?;
    if schema_mode {
        return dump_schema(&loaded, &layers);
    }
    let root = loaded.dir.join(ROOT_FILENAME);
    let text = render_dump("fr", &root, &layers, &warn)?;
    print!("{text}");
    Ok(ExitCode::SUCCESS)
}

/// Prints one pretty JSON document plus a newline to stdout, mirrors each
/// diagnostic to stderr (`fr: <level>: [<path>] <message>`), and sets the
/// exit code from completeness (dsh `runDumpConfigSchema`).
fn dump_schema(loaded: &LoadedProfile, layers: &[DumpLayer]) -> fr_config::error::Result<ExitCode> {
    let dumped = collect_config_schema(loaded, layers, &schema_lookup);
    let mut stdout = std::io::stdout().lock();
    writeln!(
        stdout,
        "{}",
        serde_json::to_string_pretty(&dumped.document).expect("schema documents are JSON values")
    )
    .map_err(|error| fr_config::Error::Io(format!("failed to write stdout: {error}")))?;
    for diagnostic in &dumped.diagnostics {
        eprintln!("{}", fr_config::schema_diagnostic_line(diagnostic));
    }
    Ok(if dumped.complete {
        ExitCode::SUCCESS
    } else {
        ExitCode::from(1)
    })
}
