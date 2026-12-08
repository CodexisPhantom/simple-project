//! Repository tooling, run as `cargo xtask <command>`.
//!
//! # Owns
//! The layering check (`cargo xtask layering`) and, later, codegen and packaging.
//!
//! # Must not
//! Be a dependency of any crate, or end up in a product binary.
//! Duplicate a rule that lives in `docs/plan/architecture.md`: this binary only enforces it.
//!
//! # Depends on
//! The `cargo metadata` output and the crates declared for xtask in `[workspace.dependencies]`.
//!
//! # Entry points
//! `cargo xtask <command>` (the alias lives in `.cargo/config.toml`).

mod layering;

use std::process::ExitCode;

fn main() -> ExitCode {
    match std::env::args().nth(1).as_deref() {
        Some("layering") => match layering::check() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("error: {error:?}");
                ExitCode::FAILURE
            }
        },
        Some(command) => {
            eprintln!("error: unknown command `{command}`");
            usage();
            ExitCode::FAILURE
        }
        None => {
            usage();
            ExitCode::FAILURE
        }
    }
}

fn usage() {
    eprintln!("usage: cargo xtask <command>\n");
    eprintln!("commands:");
    eprintln!("  layering    check the layering rules from docs/plan/architecture.md");
}
