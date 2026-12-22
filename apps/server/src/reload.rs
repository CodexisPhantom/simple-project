//! Starts a resource again when somebody saves one of its files, on a developer's server.
//!
//! The thread here looks at the folders and reads the packages, so that no tick waits for a disk.

use std::path::PathBuf;
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use std::{io, thread};

use sixm_resources::{ResourceName, ResourcePackage, Store, Unusable, Watcher};
use sixm_telemetry::{Clock, SystemClock};

use crate::resources::{Ask, Operator};

/// Time between two looks at the folders.
const EVERY: Duration = Duration::from_millis(50);

/// Where the resources that run are.
#[derive(Default)]
pub struct Folders(Mutex<Vec<(ResourceName, PathBuf)>>);

impl Folders {
    pub fn set<'a>(&self, running: impl Iterator<Item = &'a ResourcePackage>) {
        let folder = |it: &ResourcePackage| (it.manifest.name.clone(), it.root.path().to_owned());
        let folders = running.map(folder).collect();
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = folders;
    }

    fn get(&self) -> Vec<(ResourceName, PathBuf)> {
        let folders = self.0.lock();
        folders.unwrap_or_else(PoisonError::into_inner).clone()
    }
}

/// Watches the resources that run.
pub struct Reloader {
    operator: Operator,
    watcher: Watcher,
}

impl Reloader {
    pub(crate) fn new(operator: Operator) -> Self {
        let watcher = Watcher::default();
        Self { operator, watcher }
    }

    /// Looks at them on a thread of its own, which ends after the resources do.
    pub fn spawn(mut self) -> io::Result<()> {
        let thread = thread::Builder::new().name("sixm-reload".to_owned());
        thread.spawn(move || {
            while let Some(folders) = self.operator.folders() {
                let folders = folders.get();
                self.look(folders);
                thread::sleep(EVERY);
            }
        })?;
        Ok(())
    }

    fn look(&mut self, folders: Vec<(ResourceName, PathBuf)>) {
        self.watcher.watch(folders.iter().cloned());
        let changed = self.watcher.look(SystemClock.monotonic_us());
        if changed.is_empty() {
            return;
        }
        let (store, unusable) = Store::read(self.operator.config());
        for resource in changed {
            let found = folders.iter().find(|(name, _)| *name == resource);
            if let Some((_, folder)) = found {
                self.reload(resource, folder, store.clone(), &unusable);
            }
        }
    }

    fn reload(
        &self,
        resource: ResourceName,
        folder: &PathBuf,
        store: Store,
        unusable: &[Unusable],
    ) {
        let is_it = |it: &&Unusable| it.folder.canonicalize().is_ok_and(|it| it == *folder);
        if let Some(Unusable { error, .. }) = unusable.iter().find(is_it) {
            tracing::error!("reload of {resource} failed, previous version is running: {error}");
            return;
        }
        match self.operator.ask(Ask::Reload { resource, store }) {
            Ok(Some(text)) if !text.is_empty() => tracing::info!("{text}"),
            Ok(_) => {}
            Err(why) => tracing::warn!("no reload: {why}"),
        }
    }
}
