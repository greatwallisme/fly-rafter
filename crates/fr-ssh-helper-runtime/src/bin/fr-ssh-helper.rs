// Rust guideline compliant 2026-12-19
//! The private `FR_SSH` helper executable entry (`fr-ssh-helper`).

use std::io::Write;
use std::process::ExitCode;

use fr_ssh_helper_runtime::{HelperEntry, run_helper};

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    if args.next().is_some() {
        eprintln!("fr-ssh-sandbox: SSH helper accepts no command arguments");
        return ExitCode::from(127);
    }
    let entry_path = std::env::current_exe().map_err(|error| error.to_string());
    let entry_path = match entry_path {
        Ok(path) => path.to_string_lossy().into_owned(),
        Err(error) => {
            eprintln!("fr-ssh-sandbox: {error}");
            return ExitCode::from(127);
        }
    };
    let reader: Box<dyn std::io::Read + Send> = Box::new(std::io::stdin());
    let writer: Box<dyn Write + Send> = Box::new(std::io::stdout());
    let result = run_helper(HelperEntry {
        input: reader,
        output: writer,
        entry_path,
        kind: "executable".to_owned(),
    });
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("fr-ssh-sandbox: {error}");
            ExitCode::from(127)
        }
    }
}
