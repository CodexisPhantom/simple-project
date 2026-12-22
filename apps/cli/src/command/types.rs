//! `sixm types`: what an editor has to know of the API and of the manifest.

use std::path::Path;
use std::process::ExitCode;

use sixm_resources::{MANIFEST_ENTRY_PATH, Manifest, install_types};

use super::Done;

pub fn run(path: &Path) -> Done {
    let manifest = path.join(MANIFEST_ENTRY_PATH);
    let text = std::fs::read(&manifest).map_err(|it| format!("{}: {it}", manifest.display()))?;
    install_types(path, &Manifest::parse_bytes(&text)?)?;
    println!("the types are in {}", path.join("types").display());
    Ok(ExitCode::SUCCESS)
}
