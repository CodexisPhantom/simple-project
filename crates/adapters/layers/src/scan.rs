//! The first-run scan: which folders of this machine hold a layer (launcher.md §4).
//!
//! It walks the folders of [`crate::detect::candidate_roots`] and fingerprints each one.
//! Both its depth and its duration are bounded, so a large drive cannot stall the launcher.

use std::collections::{HashSet, VecDeque};
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::detect::{Detection, UnknownReason, detect};
use crate::locate::Environment;

/// How far a [`scan`] goes.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScanLimits {
    /// Directory levels below each root.
    pub depth: usize,
    /// Wall clock for the whole scan. Checked between two file system calls, so one call that
    /// blocks, on a network drive for example, can exceed it.
    pub budget: Duration,
}

impl Default for ScanLimits {
    /// The initial values of launcher.md §4, to be tuned in M5.
    fn default() -> Self {
        Self {
            depth: 4,
            budget: Duration::from_secs(2),
        }
    }
}

/// What a [`scan`] found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Scan {
    /// The folders that hold a layer executable, nearest to a root first. One whose fingerprint
    /// matches nothing is kept: the user can report it.
    pub layers: Vec<Detection>,
    /// Whether every folder within the depth was looked at before the time ran out.
    pub complete: bool,
}

/// Fingerprints `roots` and the folders below them.
///
/// Folders are visited level by level, so when the time runs out it is the deepest ones that were
/// not looked at, never a root. Links are not followed: they could lead back up. A folder that is
/// missing or cannot be read holds nothing.
pub fn scan(roots: &[PathBuf], env: &Environment, limits: ScanLimits) -> Scan {
    let started = Instant::now();
    let expired = || started.elapsed() >= limits.budget;
    let mut layers = Vec::new();
    let mut seen = HashSet::new();
    let mut waiting: VecDeque<(PathBuf, usize)> =
        roots.iter().map(|root| (root.clone(), 0)).collect();

    let mut complete = true;
    'walk: while let Some((folder, depth)) = waiting.pop_front() {
        // A remembered root is often inside one of the usual folders.
        if !seen.insert(folder.clone()) {
            continue;
        }
        if expired() {
            complete = false;
            break;
        }
        match detect(&folder, env) {
            Detection::Unknown {
                reason: UnknownReason::NoExecutable,
                ..
            } => {}
            // The `bin` of a layer that is listed: its program has the name of one that another layer
            // has in its root.
            Detection::Unknown { .. }
                if folder.parent().is_some_and(|it| is_listed(&layers, it)) => {}
            found => layers.push(found),
        }
        if depth == limits.depth {
            continue;
        }
        let Ok(entries) = fs::read_dir(&folder) else {
            continue;
        };
        for entry in entries.flatten() {
            if expired() {
                complete = false;
                break 'walk;
            }
            if entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                waiting.push_back((entry.path(), depth + 1));
            }
        }
    }
    Scan { layers, complete }
}

fn is_listed(layers: &[Detection], folder: &Path) -> bool {
    layers.iter().any(|it| match it {
        Detection::Identified { root, .. }
        | Detection::Ambiguous { root, .. }
        | Detection::Unknown { root, .. } => root == folder,
    })
}
