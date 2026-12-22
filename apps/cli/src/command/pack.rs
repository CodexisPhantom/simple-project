//! `sixm pack` and `sixm sign`.

use std::path::{Path, PathBuf};
use std::process::ExitCode;

use sixm_resources::{Config, archive_of, hex_encode, lines_for_operator, read_signing_key};

use super::Done;

pub fn pack(path: &Path, output: Option<PathBuf>) -> Done {
    let (installed, archive) = archive_of(path, &Config::default())?;
    let output = output.unwrap_or_else(|| format!("{}.sixm", installed.name()).into());
    std::fs::write(&output, archive).map_err(|error| format!("{}: {error}", output.display()))?;
    println!(
        "{}: {} {}, sha256:{}",
        output.display(),
        installed.name(),
        installed.version(),
        hex_encode(&installed.package.digest)
    );
    Ok(ExitCode::SUCCESS)
}

pub fn sign(path: &Path, key: &Path) -> Done {
    let key = read_signing_key(key)?;
    let signed = sixm_resources::sign(path, &key, &Config::default())?;
    println!("signed. A server starts it with these lines:\n");
    print!("{}", lines_for_operator(&signed.package, &key.public_key()));
    Ok(ExitCode::SUCCESS)
}
