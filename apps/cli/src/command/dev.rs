//! `sixm dev`: a server on this machine that starts a resource again when it is saved.

use std::net::SocketAddr;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitCode};

use sixm_resources::MANIFEST_ENTRY_PATH;

use super::Done;

const SERVER: &str = "sixm-server";
/// Where the server of a lone resource keeps its things. The reload does not look at hidden folders.
const FOLDER: &str = ".sixm/server";

pub fn run(path: &Path, resmon: SocketAddr) -> Done {
    let mut server = Command::new(program());
    server.arg("--resmon").arg(resmon.to_string());
    let folder = if path.join(MANIFEST_ENTRY_PATH).is_file() {
        server.arg("--resource").arg(path);
        server_folder(path)?
    } else {
        path.to_owned()
    };
    server.arg("--config").arg(folder.join("server.toml"));
    // It has the terminal: its log is there, and its console takes `restart phone`.
    let status = server.status();
    let status = status.map_err(|error| format!("{SERVER} does not run: {error}"))?;
    let code = status.code().and_then(|code| u8::try_from(code).ok());
    Ok(code.map_or(ExitCode::FAILURE, ExitCode::from))
}

/// The folder of the server of a lone resource. The server makes its files in it, not the folder.
fn server_folder(resource: &Path) -> Result<PathBuf, String> {
    let folder = resource.join(FOLDER);
    let made = std::fs::create_dir_all(&folder);
    made.map_err(|error| format!("{}: {error}", folder.display()))?;
    Ok(folder)
}

/// The server that came with this program, or the one the system knows.
fn program() -> PathBuf {
    let name = format!("{SERVER}{}", std::env::consts::EXE_SUFFIX);
    let beside = std::env::current_exe()
        .ok()
        .map(|it| it.with_file_name(&name));
    beside.filter(|it| it.is_file()).unwrap_or(name.into())
}
