//! What the player chose in the launcher of a layer. A start through SixM goes past that launcher
//! and has to keep it: the folders with their saves, the console, their mods (launcher.md §9.1).

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};

use serde_json::Value;

use crate::error::{Error, Result};
use crate::layer::LayerId;
use crate::locate::{Environment, pengvin_config};

/// The choices of the player that the start of a layer takes along.
#[derive(Debug, Default, PartialEq, Eq)]
pub(crate) struct Chosen {
    /// The console, when the layer takes one as an argument.
    pub console: Option<&'static str>,
    /// Variables of the start.
    pub variables: Vec<(&'static str, OsString)>,
    /// The files of the mods folder the player has switched on, for a layer that loads only those.
    pub mods: Vec<String>,
}

/// Reads the choices for a start of the game at `game_exe` with the layer at `root`. What the
/// layer's launcher never wrote is left out.
pub(crate) fn chosen(
    id: LayerId,
    root: &Path,
    game_exe: &Path,
    env: &Environment,
) -> Result<Chosen> {
    let game = game_exe
        .parent()
        .map(|folder| folder.as_os_str().to_owned());
    let mut chosen = match id {
        LayerId::Clancy => clancy(root)?,
        LayerId::Kelvaroq => kelvaroq(game_exe, env)?,
        LayerId::VictoryBogdy => victory_bogdy(env)?,
        LayerId::LarpMoreBetter => larp_more_better(root)?,
        _ => return Ok(Chosen::default()),
    };
    match (id, game) {
        (LayerId::Clancy, Some(game)) => chosen.variables.push(("CLANCY_GAME_DIR", game)),
        (LayerId::VictoryBogdy, Some(game)) => chosen.variables.push(("BOGDY_GAME_DIR", game)),
        _ => {}
    }
    Ok(chosen)
}

/// The text of `file`; `None` when there is none.
fn read(file: &Path) -> Result<Option<String>> {
    match std::fs::read(file) {
        Ok(bytes) => Ok(Some(
            String::from_utf8_lossy(&bytes)
                .trim_start_matches('\u{feff}')
                .to_owned(),
        )),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(None),
        Err(source) => Err(Error::File {
            path: file.to_owned(),
            source,
        }),
    }
}

fn console(text: &str) -> Option<&'static str> {
    ["series-x", "series-s"].into_iter().find(|it| *it == text)
}

/// `launcher.ini` of Clancy: `key = value` lines.
fn clancy(root: &Path) -> Result<Chosen> {
    let mut chosen = Chosen::default();
    let text = read(&root.join("launcher.ini"))?.unwrap_or_default();
    for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
        let value = value.trim();
        let variable = match key.trim() {
            "data_dir" => "CLANCY_DATA_DIR",
            "cache_dir" => "CLANCY_CACHE_DIR",
            "console" => {
                chosen.console = console(value);
                continue;
            }
            _ => continue,
        };
        if !value.is_empty() {
            chosen.variables.push((variable, root.join(value).into()));
        }
    }
    Ok(chosen)
}

/// `lmb.toml` of Larp More Better, which its program reads by itself once it is told where. Only the
/// folders that a start names have to come from here: a variable that is set wins over the file.
fn larp_more_better(root: &Path) -> Result<Chosen> {
    const FOLDERS: [&str; 5] = [
        "LARP_DATA_DIR",
        "LARP_STREAMLINE_DIR",
        "LARP_DLSS_PATH",
        "LARP_FSR_PATH",
        "LARP_XESS_PATH",
    ];
    let mut chosen = Chosen::default();
    let file = root.join("lmb.toml");
    let Some(text) = read(&file)? else {
        return Ok(chosen);
    };
    let settings: toml::Table = toml::from_str(&text).map_err(|error| Error::File {
        path: file.clone(),
        source: io::Error::new(io::ErrorKind::InvalidData, error),
    })?;
    chosen.variables.push(("LARP_CONFIG", file.into()));
    let overrides = settings.get("overrides").and_then(toml::Value::as_table);
    for (name, value) in overrides.into_iter().flatten() {
        let named = |it: &&&str| it.eq_ignore_ascii_case(name.trim());
        if let (Some(name), Some(value)) = (FOLDERS.iter().find(named), value.as_str())
            && !value.is_empty()
        {
            chosen.variables.push((name, root.join(value).into()));
        }
    }
    Ok(chosen)
}

/// A log that the layer writes outside its own folder: Kelvaroq keeps `engine.log` in
/// `KELVAROQ_LOG_DIR`, else beside the settings of its launcher.
pub fn own_log(id: LayerId, env: &Environment) -> Option<PathBuf> {
    if id != LayerId::Kelvaroq {
        return None;
    }
    let set = |name| env.variables.get(name).filter(|it| !it.is_empty());
    let folder = match set("KELVAROQ_LOG_DIR") {
        Some(folder) => PathBuf::from(folder),
        None => Path::new(set("APPDATA")?).join("Kelvaroq"),
    };
    Some(folder.join("engine.log"))
}

/// The `settings` of Kelvaroq's launcher, which is JSON. One it cannot be read from stops the
/// start: without its list of mods the player's own would be off.
fn kelvaroq(game_exe: &Path, env: &Environment) -> Result<Chosen> {
    let file = env
        .variables
        .get("APPDATA")
        .map(|folder| Path::new(folder).join("Kelvaroq").join("settings"));
    let settings = match &file {
        Some(file) => match read(file)? {
            Some(text) => serde_json::from_str(&text).map_err(|error| Error::File {
                path: file.clone(),
                source: io::Error::new(io::ErrorKind::InvalidData, error),
            })?,
            None => Value::Null,
        },
        None => Value::Null,
    };
    // Its library has a console, and maybe mods of its own, for each game.
    let is_this = |entry: &&Value| {
        let path = entry["path"].as_str().unwrap_or_default();
        path.to_lowercase() == game_exe.to_string_lossy().to_lowercase()
    };
    let entry = settings["library"]
        .as_array()
        .and_then(|games| games.iter().find(is_this))
        .unwrap_or(&Value::Null);
    let mine = match entry["ownMods"].as_bool() {
        Some(true) => entry,
        _ => &settings,
    };
    let texts = |value: &Value| -> Vec<String> {
        let items = value.as_array().into_iter().flatten();
        items.filter_map(Value::as_str).map(str::to_owned).collect()
    };
    let console = [&entry["console"], &settings["console"]]
        .into_iter()
        .find_map(|it| console(it.as_str()?))
        .unwrap_or("series-x");

    let own = env.local_appdata.join("Kelvaroq");
    let folder = |value: &Value, name: &str| match value.as_str() {
        Some(path) if !path.is_empty() => PathBuf::from(path),
        _ => own.join(name),
    };
    // A player profile has its saves in a folder of its own.
    let profile = settings["profile"].as_str().and_then(|id| {
        let profiles = settings["profiles"].as_array()?;
        profiles.iter().find(|it| it["id"] == id)?["folder"].as_str()
    });
    let data = match profile {
        Some(folder) => Path::new(folder).join("data"),
        None => folder(&settings["data"], "data"),
    };
    let cache = folder(&settings["cache"], "cache").join(console);

    let mut variables = vec![
        ("KELVAROQ_DATA_DIR", data.into()),
        ("KELVAROQ_CACHE_DIR", cache.into()),
    ];
    let hooks = texts(&mine["scriptHooks"]);
    if !hooks.is_empty() {
        variables.push(("KELVAROQ_LOAD_DLLS", hooks.join(";").into()));
    }
    Ok(Chosen {
        console: Some(console),
        variables,
        mods: texts(&mine["mods"]),
    })
}

/// The cache folder chosen in the launcher of VIctory Bogdy, the way its start script takes it.
fn victory_bogdy(env: &Environment) -> Result<Chosen> {
    let note = env
        .local_appdata
        .join("VIctoryBogdy")
        .join("launcher-cache-dir.txt");
    let cache = read(&note)?.map(|text| PathBuf::from(text.trim()));
    let is_one = |folder: &PathBuf| {
        folder.file_name().is_some_and(|name| name == "bogdy-cache")
            && folder.parent().is_some_and(Path::is_dir)
    };
    Ok(Chosen {
        variables: cache
            .filter(is_one)
            .map(|folder| ("BOGDY_CACHE_DIR", folder.into()))
            .into_iter()
            .collect(),
        ..Chosen::default()
    })
}

/// The folder of the saves that PengVIn takes: `paths.saves` of its `config.toml`, else its own. The
/// file is only read. One that cannot be, or that says something else there, is not the same as
/// none: the saves may be anywhere.
pub(crate) fn pengvin_saves(root: &Path, env: &Environment) -> Result<PathBuf> {
    let set = |name| env.variables.get(name).filter(|it| !it.is_empty());
    let home = set("HOME").map(PathBuf::from);
    let unknown = |path: PathBuf, reason: &str| Error::ModFile {
        path,
        reason: reason.to_owned(),
    };
    let nowhere = || unknown(PathBuf::from("~"), "HOME is not set");
    let file = pengvin_config(env).ok_or_else(nowhere)?;
    let text = read(&file)?.unwrap_or_default();
    let table: toml::Table = text
        .parse()
        .map_err(|_| unknown(file.clone(), "it is not TOML"))?;
    let named = table.get("paths").and_then(|paths| paths.get("saves"));
    let Some(named) = named else {
        let data = set("XDG_DATA_HOME").map(PathBuf::from);
        let data = data.filter(|it| it.is_absolute());
        let data = data.or_else(|| Some(home.as_ref()?.join(".local/share")));
        return Ok(data.ok_or_else(nowhere)?.join("PengVIn/saves"));
    };
    let named = named.as_str().filter(|it| !it.is_empty());
    let named = named.ok_or_else(|| unknown(file.clone(), "`paths.saves` is not a folder"))?;
    // As PengVIn takes it: `~` is the home folder, and it runs in its own.
    match Path::new(named).strip_prefix("~") {
        Ok(rest) => Ok(home.ok_or_else(nowhere)?.join(rest)),
        Err(_) => Ok(root.join(named)),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_of_kelvaroq_is_where_it_says_or_beside_its_settings() {
        let mut env = Environment::new("local", '/');
        assert_eq!(own_log(LayerId::Kelvaroq, &env), None);
        env.variables
            .insert("APPDATA".to_owned(), "roaming".to_owned());
        let beside = Path::new("roaming").join("Kelvaroq").join("engine.log");
        assert_eq!(own_log(LayerId::Kelvaroq, &env), Some(beside));
        assert_eq!(own_log(LayerId::Clancy, &env), None);
        env.variables
            .insert("KELVAROQ_LOG_DIR".to_owned(), "mine".to_owned());
        let mine = Path::new("mine").join("engine.log");
        assert_eq!(own_log(LayerId::Kelvaroq, &env), Some(mine));
    }
}
