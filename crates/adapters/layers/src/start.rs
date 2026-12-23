//! How the game starts: the program of the layer, its arguments and its folder (launcher.md §9.1).
//!
//! This is the whole of it. The launcher adds the path of the launch file to the environment and
//! changes nothing else there: `LARP_*` belongs to the user, also when it keeps SixM from loading.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{Error, Result};
use crate::layer::{GAME_EXE_PLACEHOLDER, LayerProfile};
use crate::locate::{Environment, exe_candidates, find_executable};

/// Holds the path of the launch file. The client also finds the file without it.
pub const LAUNCH_VARIABLE: &str = "SIXM_LAUNCH";

/// A start of a layer that has not happened yet.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Start {
    /// The program of the layer.
    pub exe: PathBuf,
    /// What it is called with.
    pub args: Vec<OsString>,
    /// The folder it runs in, which is where some layers look for their settings.
    pub cwd: PathBuf,
}

impl Start {
    /// The start of the layer at `root`, which then runs the game at `game_exe`.
    pub fn new(profile: &LayerProfile, root: &Path, game_exe: &Path) -> Result<Self> {
        let missing = || Error::ExecutableNotFound {
            profile: profile.id.as_str(),
            path: exe_candidates(profile, root)
                .into_iter()
                .next()
                .unwrap_or_default(),
        };
        let argument = |it: &String| match it.as_str() {
            GAME_EXE_PLACEHOLDER => game_exe.as_os_str().to_owned(),
            it => it.into(),
        };
        Ok(Self {
            exe: find_executable(profile, root).ok_or_else(missing)?,
            args: profile.start.args.iter().map(argument).collect(),
            // Every profile that can start says `root`.
            cwd: root.to_owned(),
        })
    }

    /// The command, after the status file of an earlier start is gone: what is there from now on is
    /// from this one. `launch` is the launch file.
    pub fn prepare(&self, status: &Path, launch: &Path) -> Result<Command> {
        match std::fs::remove_file(status) {
            Err(source) if source.kind() != io::ErrorKind::NotFound => {
                let path = status.to_owned();
                return Err(Error::File { path, source });
            }
            _ => {}
        }
        let mut command = Command::new(&self.exe);
        command
            .args(&self.args)
            .current_dir(&self.cwd)
            .env(LAUNCH_VARIABLE, launch);
        Ok(command)
    }
}

/// The variable that tells this layer to load no mods, when the user has set it. SixM cannot load
/// then, and the launcher says so instead of changing it.
pub fn mods_off<'a>(profile: &'a LayerProfile, env: &Environment) -> Option<&'a str> {
    let switch = profile.mods.disable_env.as_ref()?;
    let value = env.variables.get(&switch.name)?;
    // Any other value, `true` for one, switches nothing off.
    (value.trim() == switch.value).then_some(&switch.name)
}

#[cfg(test)]
mod tests {
    use std::fs;
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;
    use crate::layer::LayerId;
    use crate::profile::profile;

    /// A folder with the program of a layer in it.
    fn root(profile: &LayerProfile, name: &str) -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let id = (std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed));
        let root = std::env::temp_dir().join(format!("sixm-start-{name}-{}-{}", id.0, id.1));
        // Windows gives the number of a process that is gone to another one.
        let _ = fs::remove_dir_all(&root);
        let exe = &exe_candidates(profile, &root)[0];
        fs::create_dir_all(exe.parent().expect("a folder")).expect("folders");
        fs::write(exe, "").expect("a file");
        root
    }

    fn start(id: LayerId) -> (Start, PathBuf) {
        let profile = profile(id);
        let root = root(profile, id.as_str());
        let start = Start::new(profile, &root, Path::new("the game.exe")).expect("a start");
        (start, root)
    }

    #[test]
    fn argv_and_cwd_per_profile() {
        for id in [LayerId::Larp, LayerId::LarpAmd, LayerId::Revictory] {
            let (start, root) = start(id);
            assert_eq!(start.args, ["run", "the game.exe", "--execute"], "{id}");
            assert_eq!(start.cwd, root);
            assert!(start.exe.starts_with(&root) && start.exe.is_file());
        }
        assert!(start(LayerId::Victory).0.args.is_empty());
        let nowhere = Start::new(
            profile(LayerId::Larp),
            Path::new("nowhere"),
            Path::new("game"),
        );
        assert!(matches!(nowhere, Err(Error::ExecutableNotFound { .. })));
    }

    #[test]
    fn environment_carries_only_the_launch_path() {
        let (start, root) = start(LayerId::Larp);
        let launch = root.join("pending.json");
        let command = start.prepare(&root.join("status.json"), &launch);
        let command = command.expect("a command");
        // What is not listed here is inherited as it is.
        let changed: Vec<_> = command.get_envs().collect();
        assert_eq!(
            changed,
            [(LAUNCH_VARIABLE.as_ref(), Some(launch.as_os_str()))]
        );
    }

    #[test]
    fn status_file_is_deleted_before_the_spawn() {
        let (start, root) = start(LayerId::LarpAmd);
        let status = root.join("status.json");
        fs::write(&status, "of an earlier start").expect("a file");
        start
            .prepare(&status, Path::new("launch"))
            .expect("a command");
        assert!(!status.exists());
        start
            .prepare(&status, Path::new("launch"))
            .expect("none is fine too");

        // One that stays would pass for the new one.
        fs::create_dir(&status).expect("in the way");
        assert!(start.prepare(&status, Path::new("launch")).is_err());
    }

    #[test]
    fn only_the_documented_value_switches_mods_off() {
        let profile = profile(LayerId::Larp);
        let mut env = Environment::new("", '\\');
        assert_eq!(mods_off(profile, &env), None);
        for (value, is_off) in [("1", true), (" 1 ", true), ("true", false), ("0", false)] {
            env.variables
                .insert("LARP_NO_MODS".to_owned(), value.to_owned());
            assert_eq!(mods_off(profile, &env).is_some(), is_off, "{value:?}");
        }
    }
}
