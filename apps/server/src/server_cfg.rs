//! `server.cfg`: read once, at boot, from the folder of the config file.

use std::io::ErrorKind;
use std::path::Path;

use sixm_resources::{ServerConfig, parse_server_cfg};

const FILE_NAME: &str = "server.cfg";

/// Reads the `server.cfg` next to `config`. A server without one runs without resources.
pub fn load(config: &Path) -> Result<ServerConfig, String> {
    let path = config.with_file_name(FILE_NAME);
    let text = match std::fs::read_to_string(&path) {
        Ok(text) => text,
        Err(error) if error.kind() == ErrorKind::NotFound => {
            tracing::info!(path = %path.display(), "no server.cfg");
            return Ok(ServerConfig::default());
        }
        Err(error) => return Err(format!("{}: {error}", path.display())),
    };
    let parsed = parse_server_cfg(&text).map_err(|error| format!("{}: {error}", path.display()))?;
    tracing::info!(
        path = %path.display(),
        convars = parsed.convars.len(),
        resources = parsed.resources.len(),
        "server.cfg read"
    );
    if !parsed.resources.is_empty() {
        // The lifecycle that acts on these lines comes with M6.
        tracing::warn!("this version does not start resources yet");
    }
    Ok(parsed)
}
