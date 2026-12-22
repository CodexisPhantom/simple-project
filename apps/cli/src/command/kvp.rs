//! `sixm kvp delete`: forgets what a resource stored on a server.

use std::path::Path;
use std::process::ExitCode;
use std::sync::Arc;

use sixm_resources::{Config, KvpLimits, KvpStore, ResourceName};
use sixm_telemetry::SystemClock;

use super::Done;

pub fn delete(resource: &ResourceName, server: &Path) -> Done {
    let root = Config::for_root(server).kvp_root;
    let mut store = KvpStore::open(&root, KvpLimits::default(), Arc::new(SystemClock))?;
    if store.clear(resource)? {
        println!("{resource} has no values any more");
    } else {
        println!("{resource} has no values in {}", root.display());
    }
    Ok(ExitCode::SUCCESS)
}
