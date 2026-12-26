//! The check of the browser bundle before anything of it is loaded (ui.md §8).
//!
//! The launcher puts each bundle into `<SixM>\cef\<version>\` and writes `version.txt` there last,
//! with the digest of every file (launcher.md §8). That is evidence, not a trust anchor: what is in
//! the bundle was checked against the signed manifest when it was installed. When the check here
//! fails, `cef-status.toml` asks the launcher to repair it.

use std::fmt;
use std::fs;
use std::io;
use std::path::Path;

use semver::Version;
use sixm_layers::FileDigest;
use sixm_ui::CefInstallInfo;

use crate::error::{Error, Result};
use crate::wire::PROTOCOL;

/// The oldest CEF that the client runs with, from `data/cef.toml`. Spike #20 has the last word on it.
pub fn oldest_version() -> Version {
    let data = include_str!("../../../../data/cef.toml");
    let version = data.parse::<toml::Table>().ok();
    let version = version.and_then(|it| it.get("version")?.as_str()?.parse().ok());
    // A file of ours that is wrong fails the tests, not a player.
    version.unwrap_or_else(|| Version::new(u64::MAX, 0, 0))
}

const RECEIPT: &str = "version.txt";
const STATUS: &str = "cef-status.toml";
/// The program that runs the browser: on Windows CEF's `bootstrap.exe` under this name, on Linux ours.
const HELPER: &str = if cfg!(target_os = "linux") {
    "sixm-ui-helper"
} else {
    "sixm-ui-helper.exe"
};
/// The library, which is loaded by its full path only.
const LIBRARY: &str = if cfg!(target_os = "linux") {
    "libcef.so"
} else {
    "libcef.dll"
};
/// What has to be in a bundle, to be loaded or run.
const RUN: &[&str] = if cfg!(target_os = "linux") {
    &[LIBRARY, HELPER]
} else {
    // The last is what the program loads from beside it, and what is ours in it.
    &[LIBRARY, HELPER, "sixm-ui-helper.dll"]
};
/// With this beside it `bootstrap.exe` downloads and updates CEF by itself, which is the launcher's job
/// alone.
const INSTALLER: &str = "installer.json";

/// Why the bundle is not used.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    /// `missing`, `mismatch` or `corrupt`, as the launcher reads it.
    pub state: &'static str,
    /// The version that is there, empty when none says.
    pub found: String,
    /// The file that is absent or changed.
    pub file: String,
}

impl fmt::Display for Refusal {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self.state {
            "mismatch" => write!(formatter, "it has version `{}`", self.found),
            state => write!(formatter, "`{}` is {state}", self.file),
        }
    }
}

/// Where the library and the helper program are, if the bundle below `data_dir` is whole, ours and
/// unchanged. Otherwise writes why to `cef-status.toml` for the launcher. Reads every file, so it is
/// no work for a thread of the game.
pub fn check_install(data_dir: &Path) -> Result<CefInstallInfo> {
    let status = data_dir.join(STATUS);
    // A relative folder would let the system look for the files in other places.
    let data_dir = std::path::absolute(data_dir).map_err(|source| Error::Path {
        path: data_dir.to_owned(),
        source,
    })?;
    let bundles = data_dir.join("cef");
    let checked = newest(&bundles).and_then(|version| {
        let root = bundles.join(&version);
        inspect(&root, &version)?;
        Ok(CefInstallInfo {
            library_path: root.join(LIBRARY),
            helper_path: root.join(HELPER),
            install_root: root,
            version,
        })
    });
    match checked {
        Ok(info) => {
            // What an earlier session asked for is done.
            remove(&status);
            Ok(info)
        }
        Err(refusal) => {
            tracing::warn!(
                folder = %bundles.display(), state = refusal.state, file = %refusal.file,
                found = %refusal.found, "the browser bundle is not used"
            );
            tell(&status, &oldest_version().to_string(), &refusal);
            Err(Error::Install(refusal))
        }
    }
}

/// Asks the launcher to repair the bundle of `version`, whose helper speaks another protocol than
/// this client.
pub fn report_mismatch(data_dir: &Path, version: &str) {
    let refusal = Refusal {
        state: "mismatch",
        found: version.to_owned(),
        file: HELPER.to_owned(),
    };
    // The bundle that fits is the one of this protocol (ui.md §8).
    let expected = format!("{}+{PROTOCOL}", oldest_version());
    tell(&data_dir.join(STATUS), &expected, &refusal);
}

fn tell(status: &Path, expected: &str, refusal: &Refusal) {
    if let Err(error) = write_status(status, expected, refusal) {
        tracing::warn!(%error, file = %status.display(), "the launcher cannot be told");
    }
}

/// The folder of the newest bundle that is new enough. Which API its library has is for the loader to
/// see.
fn newest(bundles: &Path) -> std::result::Result<String, Refusal> {
    let oldest = oldest_version();
    let mut all: Vec<(Version, String)> = fs::read_dir(bundles)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|it| it.file_name().into_string().ok())
        // What the launcher unpacks into or moves away is no bundle.
        .filter(|it| {
            ![".part", ".old", ".trash"]
                .iter()
                .any(|end| it.ends_with(end))
        })
        .filter_map(|it| Some((it.parse().ok()?, it)))
        .collect();
    all.sort();
    let is_new_enough =
        |it: &Version| (it.major, it.minor, it.patch) >= (oldest.major, oldest.minor, oldest.patch);
    match all.pop() {
        Some((version, name)) if is_new_enough(&version) => Ok(name),
        older => Err(Refusal {
            state: if older.is_some() {
                "mismatch"
            } else {
                "missing"
            },
            found: older.map(|(_, name)| name).unwrap_or_default(),
            file: RECEIPT.to_owned(),
        }),
    }
}

fn inspect(root: &Path, version: &str) -> std::result::Result<(), Refusal> {
    let refuse = |state, found: &str, file: &str| {
        Err(Refusal {
            state,
            found: found.to_owned(),
            file: file.to_owned(),
        })
    };
    let Ok(receipt) = fs::read_to_string(root.join(RECEIPT)) else {
        return refuse("missing", "", RECEIPT);
    };
    let mut lines = receipt.lines();
    let Some(found) = lines.next().and_then(|it| it.strip_prefix("cef-version ")) else {
        return refuse("corrupt", "", RECEIPT);
    };
    if found != version {
        return refuse("mismatch", found, RECEIPT);
    }
    // Without its last line the receipt was not written to the end.
    if !lines
        .next_back()
        .is_some_and(|it| it.starts_with("sixm-build "))
    {
        return refuse("corrupt", found, RECEIPT);
    }
    let mut unlisted = RUN.to_vec();
    for needed in &unlisted {
        if !root.join(needed).is_file() {
            return refuse("missing", found, needed);
        }
    }
    if root.join(INSTALLER).exists() {
        return refuse("corrupt", found, INSTALLER);
    }
    for line in lines {
        let entry = line
            .strip_prefix("sha256:")
            .and_then(|it| it.split_once(' '));
        let Some((digest, name)) = entry.filter(|(_, name)| is_below(name)) else {
            return refuse("corrupt", found, RECEIPT);
        };
        match FileDigest::of_file(&root.join(name)) {
            Ok(real) if real.to_string() == digest => unlisted.retain(|it| *it != name),
            Err(error) if error.kind() == io::ErrorKind::NotFound => {
                return refuse("missing", found, name);
            }
            _ => return refuse("corrupt", found, name),
        }
    }
    // What is run has to be among what was checked.
    match unlisted.first() {
        Some(name) => refuse("corrupt", found, name),
        None => Ok(()),
    }
}

/// Whether `name` stays below its folder.
fn is_below(name: &str) -> bool {
    name.split('/')
        .all(|it| !it.is_empty() && !it.starts_with('.') && !it.contains(['\\', ':']))
}

/// Writes the file in one step, so the launcher never reads half of it.
fn write_status(path: &Path, expected: &str, refusal: &Refusal) -> io::Result<()> {
    let mut table = toml::Table::new();
    let mut put = |key: &str, value: &str| table.insert(key.to_owned(), value.into());
    put("state", refusal.state);
    put("expected", expected);
    put("found", &refusal.found);
    if refusal.state == "corrupt" {
        put("bad_file", &refusal.file);
    }
    let new = path.with_extension(format!("{}.part", std::process::id()));
    if let Some(folder) = path.parent() {
        fs::create_dir_all(folder)?;
    }
    fs::write(&new, table.to_string())?;
    fs::rename(&new, path).inspect_err(|_| remove(&new))
}

fn remove(path: &Path) {
    if let Err(error) = fs::remove_file(path)
        && error.kind() != io::ErrorKind::NotFound
    {
        tracing::warn!(%error, file = %path.display(), "a file stays");
    }
}
