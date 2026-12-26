//! The Proton prefix of a layer on Linux, asked of the layer's own start script (launcher.md §12).
//! The client runs inside it, so what it reads and writes is there. SixM makes no prefix and repairs
//! nothing: what is missing is said, in the words of the script where it has them.

use std::fs;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::error::{Error, Result};
use crate::layer::LayerProfile;
use crate::locate::Environment;
use crate::start::Start;

/// The flag that makes the script of a layer say what it would do, without doing it.
const ASK: &str = "--print-env";

/// The folder of SixM inside the prefix of the layer at `root`: what `%LOCALAPPDATA%\SixM` is to the
/// client. It runs the script, so never call it on the thread of the window.
pub fn data_dir(
    profile: &LayerProfile,
    root: &Path,
    game_exe: &Path,
    env: &Environment,
) -> Result<PathBuf> {
    let (said, told) = ask(profile, root, game_exe, env)?;
    let path_of = |name: &str| value_of(&told, name).map(|value| root.join(value));
    let not_set_up = |why: &str| Error::LayerNotSetUp(why.trim().to_owned());
    let Some(prefix) = path_of("WINEPREFIX") else {
        return Err(not_set_up("its start script names no Proton prefix"));
    };
    // VIctory Bogdy goes on without a Proton and names none, or the player's broken one.
    if !path_of("PROTONPATH").is_some_and(|it| it.join("proton").is_file()) {
        return Err(not_set_up(&format!("{said}\nno Proton was found")));
    }
    let user = user_folder(&prefix).ok_or_else(|| {
        let none = format!("{said}\nno Proton prefix yet at {}", prefix.display());
        not_set_up(&none)
    })?;
    let data = user.join("AppData/Local/SixM");
    if leads_out(&user, &data) {
        let why = format!("a link leads out of the Proton prefix: {}", data.display());
        return Err(not_set_up(&why));
    }
    Ok(data)
}

/// What the script says it would do, on its error output and on its output.
fn ask(
    profile: &LayerProfile,
    root: &Path,
    game_exe: &Path,
    env: &Environment,
) -> Result<(String, String)> {
    let start = Start::new(profile, root, game_exe, env)?;
    // A layer with a flake gets umu-run from it by itself.
    let mut path = env.variables.get("PATH").into_iter();
    let has_umu = path.any(|it| std::env::split_paths(it).any(|dir| dir.join("umu-run").is_file()));
    if !has_umu && !root.join("flake.nix").is_file() {
        return Err(Error::NoUmu);
    }
    // The flag goes before the game, or the script hands it on to the game.
    let (script, arguments) = start.args.split_at(1);
    let output = Command::new(&start.exe)
        .args(script)
        .arg(ASK)
        .args(arguments)
        .current_dir(&start.cwd)
        .envs(&env.variables)
        .stdin(Stdio::null())
        .output()
        .map_err(|source| {
            let path = start.exe.clone();
            Error::File { path, source }
        })?;
    let said = String::from_utf8_lossy(&output.stderr).into_owned();
    let told = String::from_utf8_lossy(&output.stdout).into_owned();
    // One of them says what is missing and ends well all the same.
    if !output.status.success() || said.lines().any(|it| it.starts_with("Missing:")) {
        return Err(Error::LayerNotSetUp(said.trim().to_owned()));
    }
    Ok((said, told))
}

/// The value of the line `NAME: value` or `NAME=value`.
fn value_of<'a>(told: &'a str, name: &str) -> Option<&'a str> {
    told.lines().find_map(|line| {
        let value = line.strip_prefix(name)?.strip_prefix([':', '='])?;
        Some(value.trim()).filter(|it| !it.is_empty())
    })
}

/// The folder that the script gives the layer in the variable `name`, as a folder of this computer.
/// The scripts name one as Wine does, where `Z:` is the root.
pub(crate) fn folder_of(
    profile: &LayerProfile,
    root: &Path,
    game_exe: &Path,
    env: &Environment,
    name: &str,
) -> Result<PathBuf> {
    let (_, told) = ask(profile, root, game_exe, env)?;
    let not_named = || Error::LayerNotSetUp(format!("its start script names no folder in {name}"));
    let value = value_of(&told, name).ok_or_else(not_named)?;
    match value
        .strip_prefix("Z:")
        .or_else(|| value.strip_prefix("z:"))
    {
        Some(rest) => Ok(PathBuf::from(rest.replace('\\', "/"))),
        // Another drive leads wherever the prefix says.
        None if value.get(1..2) == Some(":") => Err(not_named()),
        None => Ok(root.join(value)),
    }
}

/// Whether a link takes one of the folders of SixM out of the `C:` drive that `user` is on. The
/// drive itself may be wherever the player has put it.
fn leads_out(user: &Path, data: &Path) -> bool {
    let drive = user.ancestors().nth(2).map(fs::canonicalize);
    let Some(Ok(drive)) = drive else {
        return true;
    };
    ["launch", "status"].iter().any(|name| {
        let folder = data.join(name);
        // What is not there yet is made inside what is.
        let there = folder.ancestors().find(|it| it.symlink_metadata().is_ok());
        !there.is_some_and(|it| fs::canonicalize(it).is_ok_and(|it| it.starts_with(&drive)))
    })
}

/// The folder of the Windows user in a prefix that Proton has made: `steamuser`, or the only one.
fn user_folder(prefix: &Path) -> Option<PathBuf> {
    // `pfx` is what Proton makes in its folder of data, which is the prefix itself for some.
    let drives = [prefix.join("pfx/drive_c"), prefix.join("drive_c")];
    let users = drives.into_iter().find(|it| it.is_dir())?.join("users");
    let proton = users.join("steamuser");
    if proton.is_dir() {
        return Some(proton);
    }
    let entries = fs::read_dir(users).ok()?.flatten();
    let mut others = entries.filter(|it| it.file_name() != "Public" && it.path().is_dir());
    let only = others.next()?.path();
    others.next().is_none().then_some(only)
}

#[cfg(all(test, unix))]
mod tests {
    use std::os::unix::fs::symlink;

    use super::*;
    use crate::layer::LayerId;
    use crate::profile::linux_profile;

    /// A layer with a stand-in for its script, which says `script` after it has named a Proton, and
    /// an umu-run to find.
    fn layer(name: &str, script: &str) -> (PathBuf, Environment) {
        let root = std::env::temp_dir().join(format!("sixm-proton-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        for folder in ["linux", "tools", "Proton"] {
            fs::create_dir_all(root.join(folder)).expect("folders");
        }
        let script = format!("echo \"PROTONPATH=$PWD/Proton\"\n{script}");
        fs::write(root.join("linux/run.sh"), script).expect("a script");
        fs::write(root.join("tools/umu-run"), "").expect("a file");
        fs::write(root.join("Proton/proton"), "").expect("a file");
        let mut env = Environment::new("", '/');
        let path = format!("{}:/usr/bin:/bin", root.join("tools").display());
        env.variables.insert("PATH".to_owned(), path);
        (root, env)
    }

    /// The users of a prefix at `root`/`drive_c`.
    fn users(root: &Path, drive_c: &str, names: &[&str]) {
        for name in names {
            let user = root.join(drive_c).join("users").join(name);
            fs::create_dir_all(user).expect("folders");
        }
    }

    fn ask(root: &Path, env: &Environment) -> Result<PathBuf> {
        let clancy = linux_profile(LayerId::Clancy);
        data_dir(clancy, root, Path::new("/games/the game.exe"), env)
    }

    #[test]
    fn the_script_names_the_prefix() {
        // What it gets is the flag, its own arguments and the game, in this order.
        let script = r#"[ "$1|$2|$3" = "--print-env|--no-tail|/games/the game.exe" ] || exit 9
printf 'GPU vendor:    amd\nWINEPREFIX:                   %s\n' "$PWD/the prefix""#;
        let (root, env) = layer("names", script);
        users(
            &root,
            "the prefix/pfx/drive_c",
            &["Public", "steamuser", "ana"],
        );
        let found = ask(&root, &env).expect("a folder");
        assert!(!found.exists(), "SixM makes it when it writes");
        assert!(found.ends_with("pfx/drive_c/users/steamuser/AppData/Local/SixM"));
    }

    #[test]
    fn a_prefix_that_wine_made_has_the_one_user() {
        // A relative one counts from the folder of the layer.
        let (root, env) = layer("wine", "echo WINEPREFIX=p");
        users(&root, "p/drive_c", &["Public", "ana"]);
        let found = ask(&root, &env).expect("a folder");
        assert_eq!(found, root.join("p/drive_c/users/ana/AppData/Local/SixM"));
    }

    fn why(root: &Path, env: &Environment) -> String {
        match ask(root, env) {
            Err(Error::LayerNotSetUp(why)) => why,
            other => panic!("{other:?}"),
        }
    }

    #[test]
    fn what_is_missing_is_said() {
        let said = |name: &str, script: &str| {
            let (root, env) = layer(name, script);
            why(&root, &env)
        };
        let fails = said("fails", "echo 'error: no prefix.' >&2; exit 1");
        assert_eq!(fails, "error: no prefix.");
        let goes_on = said(
            "goes-on",
            "echo 'Missing: the compiler' >&2; echo WINEPREFIX=/x",
        );
        assert_eq!(goes_on, "Missing: the compiler");
        let no_prefix = said("no-prefix", "echo WINEPREFIX=/nowhere/at/all");
        assert!(
            no_prefix.contains("no Proton prefix yet at /nowhere/at/all"),
            "{no_prefix}"
        );
        let no_line = said("no-line", "true");
        assert!(no_line.contains("names no Proton prefix"), "{no_line}");
    }

    #[test]
    fn a_script_that_goes_on_without_proton_is_not_believed() {
        let (root, env) = layer(
            "no-proton",
            "echo 'Install GE-Proton' >&2; echo WINEPREFIX=p",
        );
        users(&root, "p/drive_c", &["steamuser"]);
        fs::remove_file(root.join("Proton/proton")).expect("gone");
        let why = why(&root, &env);
        assert!(why.starts_with("Install GE-Proton"), "{why}");
        assert!(why.contains("no Proton was found"), "{why}");
    }

    #[test]
    fn a_link_is_not_followed_out_of_the_prefix() {
        let (root, env) = layer("link", "echo WINEPREFIX=p");
        users(&root, "disk/drive_c", &["steamuser"]);
        fs::create_dir_all(root.join("p")).expect("folders");
        // The drive may be a link of the player's.
        symlink(root.join("disk/drive_c"), root.join("p/drive_c")).expect("a link");
        let data = ask(&root, &env).expect("a folder");
        fs::create_dir_all(&data).expect("folders");
        fs::create_dir_all(root.join("elsewhere")).expect("folders");
        for target in ["elsewhere", "gone"] {
            symlink(root.join(target), data.join("launch")).expect("a link");
            let why = why(&root, &env);
            assert!(why.contains("a link leads out"), "{why}");
            fs::remove_file(data.join("launch")).expect("gone");
        }
    }

    #[test]
    fn the_folder_that_the_script_gives_is_one_of_this_computer() {
        let cases = [
            (
                r"echo 'CLANCY_DATA_DIR:      Z:\home\ana\data'",
                "/home/ana/data",
            ),
            (r"echo 'CLANCY_DATA_DIR=Z:\mnt\my saves'", "/mnt/my saves"),
            ("echo CLANCY_DATA_DIR=/srv/data", "/srv/data"),
        ];
        let folder = |root: &Path, env: &Environment| {
            let clancy = linux_profile(LayerId::Clancy);
            let game = Path::new("/games/the game.exe");
            folder_of(clancy, root, game, env, "CLANCY_DATA_DIR")
        };
        for (n, (script, expected)) in cases.into_iter().enumerate() {
            let (root, env) = layer(&format!("folder-{n}"), script);
            let found = folder(&root, &env).expect("a folder");
            assert_eq!(found, Path::new(expected), "{script}");
        }
        for script in ["true", r"echo 'CLANCY_DATA_DIR=D:\data'"] {
            let (root, env) = layer("no-folder", script);
            let none = folder(&root, &env);
            assert!(matches!(none, Err(Error::LayerNotSetUp(_))), "{none:?}");
        }
    }

    #[test]
    fn no_umu_run_no_start() {
        let (root, env) = layer("no-umu", "echo WINEPREFIX=/x");
        fs::remove_file(root.join("tools/umu-run")).expect("gone");
        assert!(matches!(ask(&root, &env), Err(Error::NoUmu)));
    }
}
