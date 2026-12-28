//! The `fr sessions` management CLI: canonical JSONL export and import
//! (dsh `serializeSessionLog` / JSONL import; the source file is retained).
//!
//! The CLI runs without booting a profile: it resolves the sessions root
//! through the same environment chain the session store uses and reads or
//! writes the v4 artifacts directly through the persisted data provider.
//! The export/import vocabulary is permissive so unknown plugin-owned event
//! types are preserved verbatim; running plugins still fail closed on read.

use std::io::Write as _;
use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;

use fr_session::EventVocabulary;
use fr_session_data_persisted::PersistedSessionDataService;
use fr_wire::ids::SessionId;

const USAGE: &str = "Usage:\n  fr sessions export <session-id> [--out <path>]   write one stored session's canonical JSONL (stdout by default)\n  fr sessions import <path>                        import one canonical JSONL file into the sessions root (source retained)";

/// Runs one `fr sessions` subcommand.
pub fn run(argv: &[String]) -> ExitCode {
    let Some(command) = argv.first().map(String::as_str) else {
        eprintln!("{USAGE}");
        return ExitCode::from(1);
    };
    match command {
        "export" => export(&argv[1..]),
        "import" => import(&argv[1..]),
        "-h" | "--help" => {
            println!("{USAGE}");
            ExitCode::SUCCESS
        }
        other => {
            eprintln!("fr sessions: unknown command \"{other}\"");
            eprintln!("{USAGE}");
            ExitCode::from(1)
        }
    }
}

fn export(argv: &[String]) -> ExitCode {
    let mut id: Option<String> = None;
    let mut out: Option<PathBuf> = None;
    let mut index = 0;
    while index < argv.len() {
        let argument = argv[index].as_str();
        if let Some(value) = argument.strip_prefix("--out=") {
            out = Some(PathBuf::from(value));
            index += 1;
            continue;
        }
        if argument == "--out" {
            let Some(value) = argv.get(index + 1) else {
                eprintln!("fr sessions export: --out requires a path");
                return ExitCode::from(1);
            };
            out = Some(PathBuf::from(value));
            index += 2;
            continue;
        }
        if argument.starts_with('-') {
            eprintln!("fr sessions export: unknown option \"{argument}\"");
            return ExitCode::from(1);
        }
        if id.is_some() {
            eprintln!("fr sessions export: unexpected argument \"{argument}\"");
            return ExitCode::from(1);
        }
        id = Some(argument.to_owned());
        index += 1;
    }
    let Some(id) = id else {
        eprintln!("fr sessions export: a session id is required");
        return ExitCode::from(1);
    };
    let provider = match provider() {
        Ok(provider) => provider,
        Err(error) => {
            eprintln!("fr sessions export: {error}");
            return ExitCode::from(1);
        }
    };
    let text = match provider.export_text(&SessionId::new(id.clone())) {
        Ok(Some(text)) => text,
        Ok(None) => {
            eprintln!("fr sessions export: session \"{id}\" not found");
            return ExitCode::from(1);
        }
        Err(error) => {
            eprintln!("fr sessions export: {error}");
            return ExitCode::from(1);
        }
    };
    if let Some(path) = out {
        if let Err(error) = std::fs::write(&path, text.as_bytes()) {
            eprintln!(
                "fr sessions export: cannot write {}: {error}",
                path.display()
            );
            return ExitCode::from(1);
        }
        return ExitCode::SUCCESS;
    }
    let mut stdout = std::io::stdout().lock();
    if let Err(error) = stdout.write_all(text.as_bytes()) {
        eprintln!("fr sessions export: stdout write failed: {error}");
        return ExitCode::from(1);
    }
    ExitCode::SUCCESS
}

fn import(argv: &[String]) -> ExitCode {
    let Some(path) = argv.first() else {
        eprintln!("fr sessions import: a JSONL path is required");
        return ExitCode::from(1);
    };
    if argv.len() > 1 {
        eprintln!("fr sessions import: unexpected argument \"{}\"", argv[1]);
        return ExitCode::from(1);
    }
    let bytes = match fr_fs_util::read_bounded(
        std::path::Path::new(path),
        fr_fs_util::SESSION_SNAPSHOT_LIMIT,
        "session import",
    ) {
        Ok(bytes) => bytes,
        Err(error) => {
            eprintln!("fr sessions import: cannot read {path}: {error}");
            return ExitCode::from(1);
        }
    };
    let text = match String::from_utf8(bytes) {
        Ok(text) => text,
        Err(error) => {
            eprintln!("fr sessions import: {path} is not UTF-8: {error}");
            return ExitCode::from(1);
        }
    };
    let provider = match provider() {
        Ok(provider) => provider,
        Err(error) => {
            eprintln!("fr sessions import: {error}");
            return ExitCode::from(1);
        }
    };
    match provider.import_jsonl(&text) {
        Ok(id) => {
            println!("{id}");
            ExitCode::SUCCESS
        }
        Err(error) => {
            eprintln!("fr sessions import: {error}");
            ExitCode::from(1)
        }
    }
}

fn provider() -> Result<Arc<PersistedSessionDataService>, String> {
    let root = sessions_root();
    let clock: Arc<dyn Fn() -> i64 + Send + Sync> = Arc::new(|| {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |elapsed| {
                i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
            })
    });
    let warn: Arc<dyn Fn(String) + Send + Sync> = Arc::new(|message| {
        let _ = writeln!(std::io::stderr(), "fr: session: {message}");
    });
    PersistedSessionDataService::new(&root, EventVocabulary::permissive(), clock, warn)
        .map_err(|error| error.to_string())
}

/// Resolves the sessions root: `FR_SESSIONS_ROOT`, else `FR_HOME/sessions`,
/// else `$HOME/.fly-rafter/sessions`.
fn sessions_root() -> PathBuf {
    if let Ok(root) = fr_config::process::var("FR_SESSIONS_ROOT")
        && !root.trim().is_empty()
    {
        return PathBuf::from(root);
    }
    if let Ok(home) = fr_config::process::var("FR_HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home).join("sessions");
    }
    if let Ok(home) = fr_config::process::var("HOME")
        && !home.trim().is_empty()
    {
        return PathBuf::from(home).join(".fly-rafter").join("sessions");
    }
    PathBuf::from(".fly-rafter").join("sessions")
}
