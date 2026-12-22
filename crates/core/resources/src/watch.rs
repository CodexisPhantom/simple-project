//! Which resources changed on disk, for the reload of a developer's server (scripting.md §7.3).
//!
//! It looks at the folders again and again instead of asking the system for events. A look at a few
//! hundred files takes less than a millisecond, it needs no thread and no queue of its own, and it
//! works on network folders and in containers, where events get lost.

use std::collections::BTreeMap;
use std::collections::hash_map::DefaultHasher;
use std::hash::{Hash, Hasher};
use std::path::{Path, PathBuf};
use std::time::Duration;

use sixm_telemetry::MonotonicUs;

use crate::manifest::ResourceName;

/// Time without a change after which an editor is done: a save may write several files.
const QUIET: Duration = Duration::from_millis(200);
/// Time from one reload of a resource to the next.
const APART: Duration = Duration::from_millis(500);
/// Files and folders of one package that are looked at. What is behind them changes unseen.
const MAX_ENTRIES: usize = 4096;

/// The folders of the resources that run.
#[derive(Debug, Default)]
pub struct Watcher {
    folders: BTreeMap<ResourceName, Folder>,
}

#[derive(Debug)]
struct Folder {
    root: PathBuf,
    /// `None` until the first look, which counts as a change: somebody may have saved a file since
    /// the package was read.
    stamp: Option<u64>,
    /// When it changed last, until somebody was told.
    changed: Option<MonotonicUs>,
    told: Option<MonotonicUs>,
}

impl Watcher {
    /// Watches these folders from now on, and no others. One that it watches already keeps what is
    /// known of it.
    pub fn watch(&mut self, folders: impl IntoIterator<Item = (ResourceName, PathBuf)>) {
        let mut known = std::mem::take(&mut self.folders);
        for (name, root) in folders {
            let known = known.remove(&name).filter(|folder| folder.root == root);
            let folder = known.unwrap_or(Folder {
                root,
                stamp: None,
                changed: None,
                told: None,
            });
            self.folders.insert(name, folder);
        }
    }

    /// Looks at all folders, and returns the resources that changed and have been quiet since. Each
    /// is returned once per change, and once after the first look at it.
    pub fn look(&mut self, now: MonotonicUs) -> Vec<ResourceName> {
        let is_past = |then: MonotonicUs, wait: Duration| {
            u128::try_from(now.0 - then.0).is_ok_and(|since| since >= wait.as_micros())
        };
        let mut changed = Vec::new();
        for (name, folder) in &mut self.folders {
            let stamp = Some(stamp(&folder.root));
            if stamp != folder.stamp {
                folder.stamp = stamp;
                folder.changed = Some(now);
                continue;
            }
            let is_quiet = folder.changed.is_some_and(|then| is_past(then, QUIET));
            if is_quiet && folder.told.is_none_or(|then| is_past(then, APART)) {
                folder.changed = None;
                folder.told = Some(now);
                changed.push(name.clone());
            }
        }
        changed
    }
}

/// A number for the names, sizes and times of everything in a folder. Hidden folders and those of
/// package managers are left out.
fn stamp(root: &Path) -> u64 {
    let mut entries = Vec::new();
    let mut folders = vec![root.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            if entries.len() == MAX_ENTRIES {
                folders.clear();
                break;
            }
            let name = entry.file_name();
            // Links are not followed: a package may not have any.
            let Ok(metadata) = entry.metadata() else {
                continue;
            };
            if metadata.is_dir() {
                let name = name.to_string_lossy();
                if !name.starts_with('.') && name != "node_modules" {
                    folders.push(entry.path());
                }
                entries.push((entry.path(), 0, None));
            } else {
                entries.push((entry.path(), metadata.len(), metadata.modified().ok()));
            }
        }
    }
    // The disk gives them in any order.
    entries.sort();
    let mut hasher = DefaultHasher::new();
    entries.hash(&mut hasher);
    hasher.finish()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Temporary(PathBuf);

    impl Drop for Temporary {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    fn folder(tag: &str) -> Temporary {
        let name = format!("sixm-watch-{tag}-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(folder.join("server")).expect("a folder");
        std::fs::write(folder.join("server/main.lua"), "1").expect("a file");
        Temporary(folder)
    }

    fn at(ms: i64) -> MonotonicUs {
        MonotonicUs(ms * 1000)
    }

    #[test]
    fn a_save_of_several_files_counts_once_and_the_next_one_waits() {
        let Temporary(root) = &folder("save");
        let phone = ResourceName::parse("phone").expect("a name");
        let mut watcher = Watcher::default();
        watcher.watch([(phone.clone(), root.clone())]);
        let none: [ResourceName; 0] = [];
        let save = |name: &str, text: &str| std::fs::write(root.join(name), text).expect("saved");
        save("server/main.lua", "saved before the first look");
        assert_eq!(watcher.look(at(-1000)), none);
        assert_eq!(watcher.look(at(-800)), std::slice::from_ref(&phone));
        assert_eq!(watcher.look(at(0)), none);

        save("server/main.lua", "one");
        save("resource.toml", "two");
        assert_eq!(watcher.look(at(100)), none);
        save("server/more.lua", "three");
        assert_eq!(watcher.look(at(200)), none);
        assert_eq!(watcher.look(at(399)), none, "199 ms without a change");
        assert_eq!(watcher.look(at(400)), std::slice::from_ref(&phone));
        assert_eq!(watcher.look(at(700)), none, "once");

        // Quiet since 650, and 500 ms after the last one only at 900.
        save("server/main.lua", "four");
        watcher.look(at(650));
        assert_eq!(watcher.look(at(899)), none);
        // What is watched already stays as it is.
        watcher.watch([(phone.clone(), root.clone())]);
        assert_eq!(watcher.look(at(900)), std::slice::from_ref(&phone));

        std::fs::remove_file(root.join("server/more.lua")).expect("gone");
        watcher.look(at(2000));
        assert_eq!(watcher.look(at(2200)), [phone]);
        watcher.watch([]);
        save("server/main.lua", "nobody looks");
        watcher.look(at(3000));
        assert_eq!(watcher.look(at(4000)), none);
    }

    #[test]
    fn hidden_folders_do_not_count() {
        let Temporary(root) = &folder("hidden");
        std::fs::create_dir_all(root.join(".git")).expect("a folder");
        let before = stamp(root);
        std::fs::write(root.join(".git/index"), "x").expect("a file");
        assert_eq!(stamp(root), before);
        std::fs::write(root.join("server/main.lua"), "22").expect("a file");
        assert_ne!(stamp(root), before);
    }
}
