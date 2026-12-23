//! What a developer may change about the adapter.

use std::path::PathBuf;

/// Configuration of the adapter. The default is what players run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Gta6Config {
    /// Folder whose build data files go before the embedded ones. Only set in developer mode: a
    /// file there decides which addresses of the game are called.
    pub build_data_dir: Option<PathBuf>,
}
