//! Repository tooling, run as `cargo xtask <command>`.
//!
//! # Owns
//! The layering check (`cargo xtask layering`), the no-wall-clock check (`cargo xtask lints`), the
//! exit run of M3 (`cargo xtask soak`), the verdict of D1 (`cargo xtask exit-test`), what a new build
//! of the game changes (`cargo xtask build-diff`), the signed manifest of a release (`cargo xtask
//! release`), the ID that joins a Windows program to its PDB (`cargo xtask debug-id`), the license texts of the dependencies (`cargo xtask licenses`) and codegen (`cargo xtask
//! codegen`).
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

mod bench;
mod build_diff;
mod cef_bundle;
mod codegen;
mod debug_id;
mod exit_test;
mod layering;
mod licenses;
mod lints;
mod release;
mod soak;

use std::process::ExitCode;

fn main() -> ExitCode {
    let mut args = std::env::args().skip(1);
    match args.next().as_deref() {
        Some("layering") => match layering::check() {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("error: {error:?}");
                ExitCode::FAILURE
            }
        },
        Some("lints") => match lints::check(&codegen::repo_root()) {
            Ok(()) => ExitCode::SUCCESS,
            Err(error) => {
                eprintln!("error: {error:#}");
                ExitCode::FAILURE
            }
        },
        Some(command @ ("codegen" | "licenses")) => {
            let remaining: Vec<String> = args.collect();
            let check = match remaining.as_slice() {
                [] => false,
                [arg] if arg == "--check" => true,
                _ => {
                    eprintln!("error: usage: cargo xtask {command} [--check]");
                    return ExitCode::FAILURE;
                }
            };
            let run = if command == "codegen" {
                codegen::run
            } else {
                licenses::run
            };
            match run(&codegen::repo_root(), check) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("error: {error:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("bench") => {
            let remaining = args.collect::<Vec<_>>();
            match bench::run(&remaining) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("error: {error:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("soak") => {
            let remaining: Vec<String> = args.collect();
            match soak::run(&codegen::repo_root(), &remaining) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("error: {error:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("cef-bundle") => {
            let remaining: Vec<String> = args.collect();
            match cef_bundle::run(&codegen::repo_root(), &remaining) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("error: {error:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("debug-id") => {
            let remaining: Vec<String> = args.collect();
            match debug_id::run(&remaining) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("error: {error:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("release") => {
            let remaining: Vec<String> = args.collect();
            match release::run(&remaining) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("error: {error:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Some("exit-test") => {
            let remaining: Vec<String> = args.collect();
            match exit_test::run(&remaining) {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("error: {error:#}");
                    ExitCode::FAILURE
                }
            }
        }
        Some(command @ ("build-id" | "build-diff")) => {
            let remaining: Vec<String> = args.collect();
            let result = match command {
                "build-id" => build_diff::build_id(&remaining),
                _ => build_diff::run(&remaining),
            };
            match result {
                Ok(()) => ExitCode::SUCCESS,
                Err(error) => {
                    eprintln!("error: {error:#}");
                    ExitCode::FAILURE
                }
            }
        }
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
    eprintln!("  lints       check that nothing below the apps reads the wall clock");
    eprintln!("  soak        run a server and eight bots for ten minutes and judge the result");
    eprintln!("  exit-test   compare the position logs of a session with the thresholds of D1");
    eprintln!("  release     certify a release key, or write the signed manifest of a channel");
    eprintln!("  bench       compare criterion benchmarks against the stored baseline");
    eprintln!("  debug-id    give a Windows program and its PDB an ID made from the program alone");
    eprintln!("  build-id    print the identity of a game executable, as build data");
    eprintln!("  build-diff  compare the build data of two builds of the game");
    eprintln!("  licenses    write the license texts of the dependencies (--check compares)");
    eprintln!("  codegen     generate the scripting API outputs from wit/ (--check compares)");
}
