//! Detection over fixture trees: one unique match, else ask.

use std::fs;
use std::path::{MAIN_SEPARATOR, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, Instant};

use sixm_layers::detect::{candidate_roots, detect, digest};
use sixm_layers::profile::profile;
use sixm_layers::scan::scan;
use sixm_layers::{Detection, Environment, LayerId, ScanLimits, UnknownReason};

/// A folder that is removed at the end of the test.
struct Tree(PathBuf);

impl Tree {
    fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("sixm-detect-{}-{id}", std::process::id());
        let root = std::env::temp_dir().join(name);
        fs::create_dir_all(&root).expect("folder");
        Self(root)
    }

    fn with(files: &[&str]) -> Self {
        let tree = Self::new();
        tree.add("", files);
        tree
    }

    /// Creates `files` in `folder` and returns the folder.
    fn add(&self, folder: &str, files: &[&str]) -> PathBuf {
        let folder = self.0.join(folder);
        for file in files {
            let path = folder.join(file);
            fs::create_dir_all(path.parent().expect("parent")).expect("folder");
            fs::write(path, "fixture").expect("file");
        }
        folder
    }
}

impl Drop for Tree {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).ok();
    }
}

const LARP: [&str; 3] = ["bin/larp.exe", "controls.example.ini", "LICENSE.txt"];
const LARP_AMD: [&str; 3] = ["bin/larp.exe", "launcher.cmd", "bindings.ini"];

fn env() -> Environment {
    Environment::new("", MAIN_SEPARATOR)
}

fn identified(root: &Path) -> LayerId {
    match detect(root, &env()) {
        Detection::Identified { id, .. } => id,
        other => panic!("{other:?}"),
    }
}

fn unknown(root: &Path) -> UnknownReason {
    match detect(root, &env()) {
        Detection::Unknown { reason, .. } => reason,
        other => panic!("{other:?}"),
    }
}

/// The same executable and folders: only the other files differ (spike 11).
#[test]
fn larp_and_larp_amd_are_told_apart_by_the_file_set() {
    assert_eq!(identified(&Tree::with(&LARP).0), LayerId::Larp);
    assert_eq!(identified(&Tree::with(&LARP_AMD).0), LayerId::LarpAmd);

    // Files of both: neither profile may claim it.
    let mixed = Tree::with(&LARP);
    mixed.add("", &LARP_AMD);
    assert_eq!(unknown(&mixed.0), UnknownReason::NoFingerprintMatch);
}

#[test]
fn revictory_is_identified_by_its_marker() {
    let tree = Tree::with(&["ReVictory-RDNA3.exe", ".revictory-bundle"]);
    assert_eq!(identified(&tree.0), LayerId::Revictory);
}

/// Spike 11 inspected `victory.exe`. The `victory-amd.exe` of V1.3 is still to be measured.
#[test]
fn victory_is_identified_and_marked_unsupported() {
    assert_eq!(
        identified(&Tree::with(&["victory.exe"]).0),
        LayerId::Victory
    );
    assert!(!profile(LayerId::Victory).capabilities.mods_loader);
}

const CLANCY: [&str; 2] = ["bin/clancy.exe", "Clancy Launcher.exe"];
const BOGDY: [&str; 2] = ["victory-amd.exe", "scripts/settings.schema.json"];
const KELVAROQ: [&str; 2] = ["kelvaroq-cli.exe", "native/kelvaroq-engine.exe"];
const MORE_BETTER: [&str; 2] = ["larp.exe", "larp-manifest.json"];

#[test]
fn the_current_layers_are_told_from_each_other_and_from_the_older_ones() {
    for (files, id) in [
        (CLANCY, LayerId::Clancy),
        (BOGDY, LayerId::VictoryBogdy),
        (KELVAROQ, LayerId::Kelvaroq),
        (MORE_BETTER, LayerId::LarpMoreBetter),
    ] {
        assert_eq!(identified(&Tree::with(&files).0), id);

        // Beside an older layer, or another of these, the player is asked.
        for (others, other) in [
            (&LARP[..], LayerId::Larp),
            (&CLANCY[..], LayerId::Clancy),
            (&KELVAROQ[..], LayerId::Kelvaroq),
        ] {
            if other == id {
                continue;
            }
            let tree = Tree::with(&files);
            tree.add("", others);
            let Detection::Ambiguous { candidates, .. } = detect(&tree.0, &env()) else {
                panic!("{id} beside {other}");
            };
            assert!(candidates.contains(&id) && candidates.contains(&other));
        }
    }

    // The program alone is not enough where an older release has one of the same name, or where
    // the start needs a second one.
    for alone in ["victory-amd.exe", "kelvaroq-cli.exe", "larp.exe"] {
        assert_eq!(
            unknown(&Tree::with(&[alone]).0),
            UnknownReason::NoFingerprintMatch
        );
    }
}

#[test]
fn two_matching_profiles_return_ambiguous() {
    let tree = Tree::with(&LARP);
    tree.add("", &["victory.exe"]);
    let expected = Detection::Ambiguous {
        candidates: vec![LayerId::Larp, LayerId::Victory],
        root: tree.0.clone(),
    };
    assert_eq!(detect(&tree.0, &env()), expected);
}

#[test]
fn no_executable_returns_unknown() {
    // The markers alone are not a layer.
    let tree = Tree::with(&["controls.example.ini", "LICENSE.txt"]);
    assert_eq!(unknown(&tree.0), UnknownReason::NoExecutable);
    assert_eq!(
        unknown(&tree.0.join("missing")),
        UnknownReason::NoExecutable
    );
}

#[test]
fn executable_without_markers_returns_unknown() {
    let tree = Tree::with(&["bin/larp.exe"]);
    assert_eq!(unknown(&tree.0), UnknownReason::NoFingerprintMatch);
}

#[test]
fn digest_is_stable_across_runs() {
    let tree = Tree::with(&LARP);
    let first = digest(&tree.0);
    assert_eq!(digest(&tree.0), first);
    tree.add("", &["README.txt"]);
    assert_eq!(digest(&tree.0), first, "no evidence");

    let Detection::Identified { fingerprint, .. } = detect(&tree.0, &env()) else {
        panic!("larp");
    };
    assert_eq!(fingerprint, first);

    // The marker of another layer, then an update of the executable.
    tree.add("", &["launcher.cmd"]);
    let marked = digest(&tree.0);
    assert_ne!(marked, first);
    fs::write(tree.0.join("bin/larp.exe"), "a longer fixture").expect("update");
    assert_ne!(digest(&tree.0), marked);

    // Where the layer is installed does not matter.
    assert_eq!(digest(&Tree::with(&LARP).0), first);
}

#[test]
fn candidate_roots_are_the_usual_folders_and_the_remembered_ones() {
    let mut env = Environment::new("/home/ana/AppData/Local", '/');
    env.program_files = vec!["/pf".into(), "/pf86".into()];
    env.variables
        .insert("USERPROFILE".to_owned(), "/home/ana".to_owned());
    let remembered = ["/games/larp".into(), "/pf".into()];
    let expected = [
        "/pf",
        "/pf86",
        "/home/ana/AppData/Local/Programs",
        "/home/ana/Desktop",
        "/home/ana/Downloads",
        "/games/larp",
    ];
    assert_eq!(
        candidate_roots(&env, &remembered),
        expected.map(PathBuf::from)
    );
    assert_eq!(
        candidate_roots(&Environment::new("", '/'), &[]),
        [""; 0].map(PathBuf::from)
    );
}

#[test]
fn scan_offers_the_folders_with_a_layer_executable() {
    let tree = Tree::new();
    let larp = tree.add("Downloads/larp", &LARP);
    let odd = tree.add("Downloads/odd", &["bin/larp.exe"]);
    tree.add("Downloads/photos", &["a.png"]);
    // Remembered as well as found; a folder that is gone.
    let roots = [tree.0.join("Downloads"), larp.clone(), tree.0.join("gone")];
    let found = scan(&roots, &env(), ScanLimits::default());
    assert!(found.complete);
    assert_eq!(
        found.layers,
        [
            detect(&larp, &env()),
            Detection::Unknown {
                root: odd,
                reason: UnknownReason::NoFingerprintMatch
            }
        ]
    );
}

#[test]
fn scan_is_bounded() {
    let tree = Tree::new();
    let near = tree.add("1/2/3/4", &LARP);
    tree.add("1/2/3/4/5", &LARP_AMD);
    let found = scan(std::slice::from_ref(&tree.0), &env(), ScanLimits::default());
    assert!(found.complete);
    assert_eq!(found.layers, [detect(&near, &env())]);

    // 4 000 folders, more than one level.
    let wide = Tree::new();
    for index in 0..4_000 {
        let folder = format!("{}/{index}", index % 40);
        fs::create_dir_all(wide.0.join(folder)).expect("folder");
    }
    let limits = ScanLimits::default();
    let started = Instant::now();
    let found = scan(std::slice::from_ref(&wide.0), &env(), limits);
    let took = started.elapsed();
    println!("4 041 folders in {took:?}, complete: {}", found.complete);
    // A little more than the budget: the call that runs when it ends is not cut short.
    assert!(
        took < limits.budget + Duration::from_millis(500),
        "{took:?}"
    );

    let none = ScanLimits {
        budget: Duration::ZERO,
        ..limits
    };
    let found = scan(std::slice::from_ref(&tree.0), &env(), none);
    assert!(!found.complete && found.layers.is_empty());
}

#[cfg(unix)]
#[test]
fn scan_does_not_follow_links() {
    let tree = Tree::new();
    let larp = tree.add("larp", &LARP);
    std::os::unix::fs::symlink(&tree.0, tree.0.join("loop")).expect("link");
    let found = scan(std::slice::from_ref(&tree.0), &env(), ScanLimits::default());
    assert_eq!(found.layers, [detect(&larp, &env())]);
}
