//! How the game starts: the program of the layer, its arguments and its folder (launcher.md §9.1).
//!
//! The launcher adds the path of the launch file to the environment, and what the profile needs
//! for a start that goes past the launcher of the layer. A variable the player has set stays, also
//! when it keeps SixM from loading. The one exception is the list of mods, to which ours is added.
//!
//! On Linux the start is the script of the layer (§12), which makes its own environment. What the
//! client reads is inside the Proton prefix there ([`crate::proton`]), and no path of this computer
//! goes into the game.

use std::collections::BTreeMap;
use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::process::Command;

use crate::error::{Error, Result};
use crate::layer::{CONSOLE_PLACEHOLDER, GAME_DIR_PLACEHOLDER, GAME_EXE_PLACEHOLDER, LayerProfile};
use crate::locate::{Environment, exe_candidates, find_executable, resolve_folders, resolve_spec};
use crate::own;
use crate::process::STARTED_VARIABLE;
use crate::shadow::CLIENT_DLL;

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
    /// The variables it gets beside those of the launcher.
    pub env: Vec<(String, OsString)>,
    /// A script under Proton, which gets no path of the launch file.
    pub is_script: bool,
}

impl Start {
    /// The start of the layer at `root`, which then runs the game at `game_exe`.
    pub fn new(
        profile: &LayerProfile,
        root: &Path,
        game_exe: &Path,
        env: &Environment,
    ) -> Result<Self> {
        if let Some(script) = &profile.start.script {
            return Self::script(profile, script, root, game_exe);
        }
        let missing = || Error::ExecutableNotFound {
            profile: profile.id.as_str(),
            path: exe_candidates(profile, root)
                .into_iter()
                .next()
                .unwrap_or_default(),
        };
        let exe = find_executable(profile, root).ok_or_else(missing)?;
        let chosen = own::chosen(profile.id, root, game_exe, env)?;
        let argument = |it: &String| match it.as_str() {
            GAME_EXE_PLACEHOLDER => game_exe.as_os_str().to_owned(),
            GAME_DIR_PLACEHOLDER => game_exe.parent().unwrap_or(game_exe).as_os_str().to_owned(),
            CONSOLE_PLACEHOLDER => chosen.console.unwrap_or("series-x").into(),
            it => it.into(),
        };
        Ok(Self {
            env: variables(profile, root, env, &chosen)?,
            exe,
            args: profile.start.args.iter().map(argument).collect(),
            // Every profile that can start says `root`.
            cwd: root.to_owned(),
            is_script: false,
        })
    }

    /// `bash` runs it, so that a package that lost its execute bits starts too.
    fn script(profile: &LayerProfile, script: &str, root: &Path, game_exe: &Path) -> Result<Self> {
        let script = root.join(script);
        if !script.is_file() {
            return Err(Error::ExecutableNotFound {
                profile: profile.id.as_str(),
                path: script,
            });
        }
        let game_dir = game_exe.parent().unwrap_or(game_exe);
        let argument = |it: &String| match it.as_str() {
            GAME_EXE_PLACEHOLDER => game_exe.as_os_str().to_owned(),
            GAME_DIR_PLACEHOLDER => game_dir.as_os_str().to_owned(),
            it => it.into(),
        };
        let arguments = profile.start.args.iter().map(argument);
        Ok(Self {
            exe: "bash".into(),
            args: [script.into_os_string()]
                .into_iter()
                .chain(arguments)
                .collect(),
            cwd: root.to_owned(),
            env: Vec::new(),
            is_script: true,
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
            .envs(self.env.iter().map(|(name, value)| (name, value)))
            // By this `process::end` knows what came of the start.
            .env(STARTED_VARIABLE, std::process::id().to_string());
        if self.is_script {
            command.env_remove(LAUNCH_VARIABLE);
        } else {
            command.env(LAUNCH_VARIABLE, launch);
        }
        Ok(command)
    }
}

/// The variables of a start: the folders of the profile, over them what the player chose in the
/// layer's launcher, and over both what they have set themselves.
fn variables(
    profile: &LayerProfile,
    root: &Path,
    env: &Environment,
    chosen: &own::Chosen,
) -> Result<Vec<(String, OsString)>> {
    let mut variables = BTreeMap::new();
    for (name, folder) in &profile.start.env {
        let folder = resolve_spec(profile, folder, root, env)?;
        variables.insert(name.clone(), folder.into_os_string());
    }
    let chosen_ones = chosen.variables.iter().cloned();
    variables.extend(chosen_ones.map(|(name, value)| (name.to_owned(), value)));
    let set = |name: &str| env.variables.get(name).filter(|value| !value.is_empty());
    variables.retain(|name, _| set(name).is_none());
    if let Some(name) = &profile.mods.folder_env {
        // The player's own, when they have one.
        let folder = resolve_folders(profile, root, env)?.install;
        variables.insert(name.clone(), folder.into_os_string());
    }
    if let Some(name) = &profile.mods.list_env {
        let list = set(name).cloned().unwrap_or_else(|| chosen.mods.join(";"));
        variables.insert(name.clone(), with_ours(&list).into());
    }
    Ok(variables.into_iter().collect())
}

/// The list of a `list_env` with our DLL in it, once.
fn with_ours(list: &str) -> String {
    if list.trim().eq_ignore_ascii_case("all") {
        return list.to_owned();
    }
    let names = list.split(';').map(str::trim).filter(|it| !it.is_empty());
    let mut names: Vec<&str> = names.collect();
    if !names.iter().any(|it| it.eq_ignore_ascii_case(CLIENT_DLL)) {
        names.push(CLIENT_DLL);
    }
    names.join(";")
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
        let start =
            Start::new(profile, &root, Path::new("the game.exe"), &env(&[])).expect("a start");
        (start, root)
    }

    /// The environment of a player, with these variables.
    fn env(variables: &[(&str, &str)]) -> Environment {
        let mut env = Environment::new("local", std::path::MAIN_SEPARATOR);
        env.variables = variables
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        env
    }

    fn started(id: LayerId, root: &Path, game: &Path, env: &Environment) -> Start {
        Start::new(profile(id), root, game, env).expect("a start")
    }

    fn of<'a>(start: &'a Start, name: &str) -> Option<&'a str> {
        let found = start.env.iter().find(|(it, _)| it == name);
        found.and_then(|(_, value)| value.to_str())
    }

    fn path(parts: &[&str]) -> String {
        let path: PathBuf = parts.iter().collect();
        path.to_str().expect("text").to_owned()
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
            &env(&[]),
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
        let launcher = OsString::from(std::process::id().to_string());
        assert_eq!(
            changed,
            [
                (LAUNCH_VARIABLE.as_ref(), Some(launch.as_os_str())),
                (STARTED_VARIABLE.as_ref(), Some(launcher.as_os_str())),
            ]
        );
    }

    #[test]
    fn clancy_gets_the_folders_and_the_console_of_its_launcher() {
        let root = root(profile(LayerId::Clancy), "clancy");
        let text = root.to_str().expect("text");
        let game = Path::new("dump").join("game.exe");

        let start = started(LayerId::Clancy, &root, &game, &env(&[]));
        let game_text = game.to_str().expect("text");
        assert_eq!(
            start.args,
            ["run", game_text, "--execute", "--console", "series-x"]
        );
        assert_eq!(of(&start, "CLANCY_DATA_DIR"), Some(&*path(&[text, "data"])));
        assert_eq!(
            of(&start, "CLANCY_CACHE_DIR"),
            Some(&*path(&[text, "cache"]))
        );
        assert_eq!(of(&start, "CLANCY_GAME_DIR"), Some("dump"));

        let ini = "; mine\r\nconsole = series-s\r\ndata_dir = saves\r\ncache_dir =\r\n";
        fs::write(root.join("launcher.ini"), ini).expect("a file");
        let start = started(LayerId::Clancy, &root, &game, &env(&[]));
        assert_eq!(start.args[4], "series-s");
        assert_eq!(
            of(&start, "CLANCY_DATA_DIR"),
            Some(&*path(&[text, "saves"]))
        );
        assert_eq!(
            of(&start, "CLANCY_CACHE_DIR"),
            Some(&*path(&[text, "cache"]))
        );

        // What the player has set is inherited, not set over.
        let mine = env(&[("CLANCY_DATA_DIR", "elsewhere")]);
        let start = started(LayerId::Clancy, &root, &game, &mine);
        assert_eq!(of(&start, "CLANCY_DATA_DIR"), None);
    }

    #[test]
    fn victory_bogdy_is_given_our_folder_beside_the_players() {
        let root = root(profile(LayerId::VictoryBogdy), "bogdy");
        let game = Path::new("dump").join("game.exe");
        let ours = path(&["local", "SixM", "mods", "victory-bogdy"]);

        let start = started(LayerId::VictoryBogdy, &root, &game, &env(&[]));
        assert_eq!(of(&start, "BOGDY_MODS_DIR"), Some(&*ours));
        let data = path(&["local", "VIctoryBogdy", "data"]);
        assert_eq!(of(&start, "BOGDY_DATA_DIR"), Some(&*data));

        // A folder of the player stays the one that is read, and ours goes into it.
        let mine = env(&[("BOGDY_MODS_DIR", "my mods")]);
        let folders = resolve_folders(profile(LayerId::VictoryBogdy), &root, &mine);
        let folders = folders.expect("folders");
        assert_eq!(folders.install, root.join("my mods"));
        assert_eq!(folders.folders[0], folders.install);
        assert_eq!(folders.folders[1], root.join("mods"));
        let start = started(LayerId::VictoryBogdy, &root, &game, &mine);
        assert_eq!(of(&start, "BOGDY_MODS_DIR"), folders.install.to_str());
    }

    #[test]
    fn kelvaroq_keeps_the_mods_of_the_player() {
        let root = root(profile(LayerId::Kelvaroq), "kelvaroq");
        let roaming = root.join("roaming");
        let roaming = roaming.to_str().expect("text");
        let game = Path::new("dump").join("game.exe");
        let own = env(&[("APPDATA", roaming)]);

        // Its launcher was never opened.
        let start = started(LayerId::Kelvaroq, &root, &game, &own);
        let game_text = game.to_str().expect("text");
        assert_eq!(
            start.args,
            ["play", "--console", "series-x", "--", game_text]
        );
        assert_eq!(of(&start, "KELVAROQ_MODS"), Some(CLIENT_DLL));
        let cache = path(&["local", "Kelvaroq", "cache", "series-x"]);
        assert_eq!(of(&start, "KELVAROQ_CACHE_DIR"), Some(&*cache));
        assert_eq!(of(&start, "KELVAROQ_LOAD_DLLS"), None);

        let file = Path::new(roaming).join("Kelvaroq").join("settings");
        fs::create_dir_all(file.parent().expect("a folder")).expect("folders");
        let settings = serde_json::json!({
            "console": "series-x", "data": "saves", "cache": "shaders",
            "mods": ["a.dll", "b.dll"], "scriptHooks": ["hook.dll"],
            "library": [{
                "path": game_text.to_uppercase(), "console": "series-s",
                "ownMods": false, "mods": ["not this.dll"],
            }],
        });
        fs::write(&file, settings.to_string()).expect("a file");
        let start = started(LayerId::Kelvaroq, &root, &game, &own);
        assert_eq!(start.args[2], "series-s");
        let list = format!("a.dll;b.dll;{CLIENT_DLL}");
        assert_eq!(of(&start, "KELVAROQ_MODS"), Some(&*list));
        assert_eq!(of(&start, "KELVAROQ_LOAD_DLLS"), Some("hook.dll"));
        assert_eq!(of(&start, "KELVAROQ_DATA_DIR"), Some("saves"));
        let cache = path(&["shaders", "series-s"]);
        assert_eq!(of(&start, "KELVAROQ_CACHE_DIR"), Some(&*cache));

        // Mods of its own for this game, and a player profile with its own saves.
        let settings = serde_json::json!({
            "mods": ["a.dll"], "profile": "p",
            "profiles": [{ "id": "p", "folder": "theirs" }],
            "library": [{ "path": game_text, "ownMods": true, "mods": ["c.dll"] }],
        });
        fs::write(&file, settings.to_string()).expect("a file");
        let start = started(LayerId::Kelvaroq, &root, &game, &own);
        let list = format!("c.dll;{CLIENT_DLL}");
        assert_eq!(of(&start, "KELVAROQ_MODS"), Some(&*list));
        assert_eq!(
            of(&start, "KELVAROQ_DATA_DIR"),
            Some(&*path(&["theirs", "data"]))
        );

        // A list the player has set themselves is the one that ours is added to.
        for (mine, then) in [
            ("x.dll", format!("x.dll;{CLIENT_DLL}")),
            ("SIXM-CLIENT.DLL;x.dll", "SIXM-CLIENT.DLL;x.dll".to_owned()),
            ("all", "all".to_owned()),
        ] {
            let set = env(&[("APPDATA", roaming), ("KELVAROQ_MODS", mine)]);
            let start = started(LayerId::Kelvaroq, &root, &game, &set);
            assert_eq!(of(&start, "KELVAROQ_MODS"), Some(&*then));
        }

        // Without the list there is no start: the mods of the player would be off.
        fs::write(&file, "{ not this").expect("a file");
        let broken = Start::new(profile(LayerId::Kelvaroq), &root, &game, &own);
        assert!(matches!(broken, Err(Error::File { path, .. }) if path == file));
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
    fn larp_more_better_starts_the_program_it_made() {
        let id = LayerId::LarpMoreBetter;
        let (start, root) = start(id);
        assert!(start.args.is_empty());
        assert_eq!(
            (start.exe.clone(), start.cwd.clone()),
            (root.join("larp.exe"), root.clone())
        );
        let folder = |name: &str| of(&start, name).map(PathBuf::from);
        assert_eq!(folder("LARP_DATA_DIR"), Some(root.join("data")));
        assert_eq!(folder("LARP_FSR_PATH"), Some(root.join("bin/fsr")));
        // Its launcher was never opened, so it has no settings to name.
        assert_eq!(folder("LARP_CONFIG"), None);

        let file = root.join("lmb.toml");
        let settings =
            "[overrides]\nlarp_data_dir = \"mine\"\nLARP_HDR = \"1\"\nLARP_XESS_PATH = \"\"\n";
        fs::write(&file, settings).expect("a file");
        let game = Path::new("the game.exe");
        let start = started(id, &root, game, &env(&[]));
        let folder = |name: &str| of(&start, name).map(PathBuf::from);
        assert_eq!(folder("LARP_CONFIG"), Some(file.clone()));
        assert_eq!(folder("LARP_DATA_DIR"), Some(root.join("mine")));
        assert_eq!(folder("LARP_XESS_PATH"), Some(root.join("bin/xess")));
        assert_eq!(folder("LARP_HDR"), None, "the program reads it itself");

        fs::write(&file, "[overrides").expect("a file");
        let broken = Start::new(profile(id), &root, game, &env(&[]));
        assert!(matches!(broken, Err(Error::File { .. })));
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

    #[test]
    fn a_script_of_linux_gets_the_game_and_no_path_of_the_launch_file() {
        let clancy = crate::profile::linux_profile(LayerId::Clancy);
        let root = root(clancy, "script");
        let game = Path::new("/games/vi/the game.exe");
        let nowhere = Start::new(clancy, &root, game, &env(&[]));
        assert!(
            matches!(nowhere, Err(Error::ExecutableNotFound { .. })),
            "{nowhere:?}"
        );
        for script in ["linux/run.sh", "linux/play.sh"] {
            fs::create_dir_all(root.join("linux")).expect("folders");
            fs::write(root.join(script), "").expect("a script");
        }
        let start = Start::new(clancy, &root, game, &env(&[("SIXM_LAUNCH", "x")]));
        let start = start.expect("a start");
        assert_eq!(start.exe, Path::new("bash"));
        let script = root.join("linux/run.sh").into_os_string();
        assert_eq!(start.args, [script, "--no-tail".into(), game.into()]);
        assert!(start.env.is_empty(), "the script makes its own environment");
        let command = start.prepare(&root.join("status"), &root.join("launch"));
        let removed = command.expect("a command");
        let launch = removed.get_envs().find(|it| it.0 == LAUNCH_VARIABLE);
        assert_eq!(launch.map(|it| it.1), Some(None));
        let bogdy = crate::profile::linux_profile(LayerId::VictoryBogdy);
        let start = Start::new(bogdy, &root, game, &env(&[])).expect("a start");
        assert_eq!(start.args[1..], ["/games/vi"]);
    }
}
