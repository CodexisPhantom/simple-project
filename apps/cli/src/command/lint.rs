//! `sixm lint`: what is wrong with a resource.

use std::path::Path;
use std::process::ExitCode;

use sixm_resources::{Config, Installed, Level, lint};

use super::Done;

pub fn run(path: &Path) -> Done {
    // A package that does not load is one finding, and nothing else can be said about it.
    let package = Installed::read(path, &Config::default())?.package;
    let mut findings = sixm_scripting::syntax(&package)?;
    findings.extend(lint(&package));
    for finding in &findings {
        println!("{finding}");
    }
    let errors = findings.iter().filter(|it| it.level == Level::Error);
    let errors = errors.count();
    let (name, version) = (&package.manifest.name, &package.manifest.version);
    let warnings = findings.len() - errors;
    println!("{name} {version}: {errors} errors, {warnings} warnings");
    Ok(if errors == 0 {
        ExitCode::SUCCESS
    } else {
        ExitCode::FAILURE
    })
}
