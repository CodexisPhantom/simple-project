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

/// Time between two looks at the folders. A look goes through every file of every resource: with
/// 100 resources of a dozen files, twenty looks a second were a tenth of a core.
const EVERY: Duration = Duration::from_millis(500);
/// Looks from a reload to the line with what the resource costs since then: half a second.
const LOOKS_TO_COST: u32 = 1;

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
    /// What was reloaded, and the looks until its cost is told.
    reloaded: Vec<(ResourceName, u32)>,
}

impl Reloader {
    pub(crate) fn new(operator: Operator) -> Self {
        Self {
            operator,
            watcher: Watcher::default(),
            reloaded: Vec::new(),
        }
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
        for (_, looks) in &mut self.reloaded {
            *looks -= 1;
        }
        for (resource, _) in self.reloaded.extract_if(.., |(_, looks)| *looks == 0) {
            if let Ok(Some(cost)) = self.operator.ask(Ask::Cost(resource)) {
                tracing::info!("resmon: {cost}");
            }
        }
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
        &mut self,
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
        let ask = Ask::Reload {
            resource: resource.clone(),
            store,
        };
        match self.operator.ask(ask) {
            Ok(Some(text)) if !text.is_empty() => {
                tracing::info!("{text}");
                self.reloaded.retain(|(known, _)| *known != resource);
                self.reloaded.push((resource, LOOKS_TO_COST));
            }
            Ok(_) => {}
            Err(why) => tracing::warn!("no reload: {why}"),
        }
    }
}
