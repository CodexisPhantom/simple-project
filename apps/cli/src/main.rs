//! `sixm`: what the author of a resource types (scripting.md §7.8).
//!
//! # Owns
//! The command line of `sixm`, what it prints and its exit codes: 0, 1 when something is wrong with
//! the resource or the machine, 2 for a command line it does not understand.
//!
//! # Must not
//! Hold logic worth a test (layering rule 6): every command is a call into a crate.
//!
//! # Depends on
//! `sixm-resources` for packages, archives, signatures, the lint and the scaffold, `sixm-scripting`
//! for the syntax of scripts and the stream of the profiler, `sixm-spec` for tests, `sixm-security`
//! for keys, `sixm-telemetry` for the clock. `sixm dev` runs the program `sixm-server`.
//!
//! # Entry points
//! `main`.

mod args;
mod command;

use std::process::ExitCode;

fn main() -> ExitCode {
    let command = match args::parse(std::env::args_os().skip(1)) {
        Ok(Some(command)) => command,
        Ok(None) => {
            print!("{}", args::USAGE);
            return ExitCode::SUCCESS;
        }
        Err(error) => {
            eprint!("error: {error}\n\n{}", args::USAGE);
            return ExitCode::from(2);
        }
    };
    match command.run() {
        Ok(code) => code,
        Err(error) => {
            eprintln!("error: {error}");
            ExitCode::FAILURE
        }
    }
}
