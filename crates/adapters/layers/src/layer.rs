//! `LayerId`, `LayerProfile` and the data types parsed from `data/layers/*.toml`.

use std::collections::BTreeMap;
use std::fmt;

use serde::{Deserialize, Serialize};

/// The profile schema version this build accepts.
pub const PROFILE_SCHEMA: u32 = 1;

/// The argument placeholder in `[start].args` replaced by the full path to the title executable.
pub const GAME_EXE_PLACEHOLDER: &str = "{game_exe}";

/// The argument placeholder replaced by the console the player chose in the layer's own launcher.
pub const CONSOLE_PLACEHOLDER: &str = "{console}";

/// The argument placeholder replaced by the folder of the title executable.
pub const GAME_DIR_PLACEHOLDER: &str = "{game_dir}";

/// The marker used by profile fields whose value has not been measured yet.
pub const TO_MEASURE: &str = "to measure";

/// The layer profiles known to SixM.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum LayerId {
    /// Clancy (`ka1qux/clancy-larp`).
    Clancy,
    /// VIctory Bogdy with engine 3.
    VictoryBogdy,
    /// Kelvaroq (`fablinoo/kelvaroq`).
    Kelvaroq,
    /// PengVIn, a Linux program that runs the game itself.
    Pengvin,
    /// Larp More Better from 0.9.0 on, which makes a program out of the game.
    LarpMoreBetter,
    /// Upstream larp (`larpcity/larp`).
    Larp,
    /// The larp-amd fork (`iceboerg00/larp-amd`).
    LarpAmd,
    /// ReVictory-RDNA3, larp's loader plus ReVictory's launcher/runtime changes.
    Revictory,
    /// VIctory (victory-bogdy); detected, unsupported because no release inspected ships a loader.
    Victory,
}

impl LayerId {
    /// Every layer profile, in the order the launcher lists them.
    pub const ALL: [Self; 9] = [
        Self::Clancy,
        Self::VictoryBogdy,
        Self::Kelvaroq,
        Self::Pengvin,
        Self::LarpMoreBetter,
        Self::Larp,
        Self::LarpAmd,
        Self::Revictory,
        Self::Victory,
    ];

    /// The profile id string (the name of its file).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Clancy => "clancy",
            Self::VictoryBogdy => "victory-bogdy",
            Self::Kelvaroq => "kelvaroq",
            Self::Pengvin => "pengvin",
            Self::LarpMoreBetter => "larp-more-better",
            Self::Larp => "larp",
            Self::LarpAmd => "larp-amd",
            Self::Revictory => "revictory",
            Self::Victory => "victory",
        }
    }

    /// Parse a profile id string.
    pub fn parse(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|id| id.as_str() == value)
    }
}

impl fmt::Display for LayerId {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str(self.as_str())
    }
}

/// One parsed `data/layers/<id>.toml` profile.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerProfile {
    /// Profile schema version ([`PROFILE_SCHEMA`]).
    pub schema: u32,
    /// The layer this profile describes.
    pub id: LayerId,
    /// Human-readable layer name.
    pub display_name: String,
    /// Upstream source URL of the layer.
    pub source: String,
    /// Which client files the layer takes.
    #[serde(default)]
    pub client: ClientFiles,
    /// Executable names and where they sit under the layer root.
    pub executables: Executables,
    /// Offline file-set evidence used by [`crate::detect`].
    pub fingerprint: Fingerprint,
    /// Mods folders in loader order and the per-user install folder.
    pub mods: ModsSpec,
    /// Exact argv and working directory that run the layer.
    pub start: StartSpec,
    /// Capability flags backed by the spike runs.
    pub capabilities: LayerCapabilities,
    /// Whether the launcher installs into this layer.
    pub support: SupportSpec,
    /// What differs on Linux, where the layer starts through its own script under Proton. Absent
    /// when nobody has read how that goes.
    #[serde(default)]
    pub linux: Option<LinuxSpec>,
    /// Where the layer keeps the saves; absent when nobody has read that, and then SixM copies none.
    #[serde(default)]
    pub saves: Option<SavesSpec>,
}

/// The data folder of a layer. The saves of a game are in `<it>/<title id>/saves`.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SavesSpec {
    /// The value this variable has at the start of the layer.
    Variable(String),
    /// `paths.saves` in the `config.toml` of PengVIn.
    PengvinConfig,
}

/// The Linux side of a layer (launcher.md §12).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LinuxSpec {
    /// The start script, relative to the layer root; absent when the layer has no Linux version.
    #[serde(default)]
    pub script: Option<String>,
    /// What the script is called with, `{game_exe}` or `{game_dir}` in it.
    #[serde(default)]
    pub args: Vec<String>,
    /// Takes the place of [`ModsSpec::folders`]: those the launcher reaches without the prefix.
    #[serde(default)]
    pub folders: Vec<FolderSpec>,
    /// Takes the place of [`ModsSpec::install_folder`].
    #[serde(default)]
    pub install_folder: Option<FolderSpec>,
}

/// The files of the client that a layer takes.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum ClientFiles {
    /// `sixm-client.dll`, which a Windows program loads, directly or under Proton.
    #[default]
    Dll,
    /// The mod package of PengVIn: a Linux library, its helper program and `mod.toml`.
    Pengvin,
}

impl ClientFiles {
    /// The name of the library that the layer loads.
    pub const fn library(self) -> &'static str {
        match self {
            Self::Dll => crate::shadow::CLIENT_DLL,
            Self::Pengvin => "libsixm_client_pengvin.so",
        }
    }
}

/// Executable names of a layer and the directories they are searched in relative to the root.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Executables {
    /// File names of the layer executable (`larp.exe`, `ReVictory-RDNA3.exe`, `victory.exe`).
    pub names: Vec<String>,
    /// Process names the launcher looks for while the game runs.
    pub process_names: Vec<String>,
    /// Directories relative to the root, checked in order; `""` means the root itself.
    pub dirs: Vec<String>,
}

/// Offline fingerprint evidence read directly from an install folder.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Fingerprint {
    /// Whether the release executable embeds a PE version resource (RT_VERSION / VS_VERSION_INFO).
    pub version_resource: Evidence,
    /// Relative files of which at least one must exist; empty means no requirement.
    #[serde(default)]
    pub files_any: Vec<String>,
    /// Relative files that must all be absent.
    #[serde(default)]
    pub files_none: Vec<String>,
    /// Relative directories of which at least one must exist; empty means no requirement.
    #[serde(default)]
    pub dirs_any: Vec<String>,
}

/// A three-valued fact recorded by the spike: present, absent, or not measured yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Evidence {
    /// The fact is present (for [`Fingerprint::version_resource`], the PE has the resource).
    #[serde(rename = "present")]
    Present,
    /// The fact is absent (for [`Fingerprint::version_resource`], no version resource).
    #[serde(rename = "absent")]
    Absent,
    /// The fact has not been measured yet and must not be asserted.
    #[serde(rename = "to measure")]
    ToMeasure,
}

/// Mods folders and install folder declaration.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ModsSpec {
    /// Loader scan order, first wins; empty when the layer has no mods loader.
    pub folders: Vec<FolderSpec>,
    /// A variable that names a folder the loader reads first. The player's value takes the place of
    /// the first of `folders`; without one the start sets it to that folder.
    #[serde(default)]
    pub folder_env: Option<String>,
    /// A variable that names the files of the folder that load, `;` between them, or `all`. The
    /// start adds ours to what the player has.
    #[serde(default)]
    pub list_env: Option<String>,
    /// The per-user folder the launcher installs `sixm-client.dll` into; absent when unsupported.
    #[serde(default)]
    pub install_folder: Option<FolderSpec>,
    /// Environment switch that disables the loader, when the layer has one.
    #[serde(default)]
    pub disable_env: Option<DisableEnv>,
    /// Loader log file name, or the `to measure` marker when no run recorded it.
    #[serde(default)]
    pub loader_log: Option<String>,
}

/// A folder relative to one of the injected environment bases.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FolderSpec {
    /// Which base directory the suffix hangs off.
    pub kind: FolderKind,
    /// Slash-separated relative suffix resolved with the environment separator.
    pub suffix: String,
}

/// Base directory kinds for [`FolderSpec`].
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum FolderKind {
    /// The detected layer root (for larp, the folder containing `bin\`).
    #[serde(rename = "root")]
    Root,
    /// The directory containing the layer executable.
    #[serde(rename = "exe_dir")]
    ExeDir,
    /// The parent of the executable's directory (`<exe-dir>\..`).
    #[serde(rename = "exe_dir_parent")]
    ExeDirParent,
    /// The injected per-user application data folder (`%LOCALAPPDATA%`).
    #[serde(rename = "local_appdata")]
    LocalAppData,
}

/// Environment switch that turns the layer's mods loader off.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DisableEnv {
    /// Variable name (`LARP_NO_MODS`).
    pub name: String,
    /// The exact trimmed value that disables loading (`1`).
    pub value: String,
}

/// How the launcher starts the layer to run its mods loader.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StartSpec {
    /// The script that starts the layer instead of its program; set for Linux from [`LinuxSpec`].
    #[serde(skip)]
    pub script: Option<String>,
    /// Arguments after the executable; `{game_exe}` is replaced with the title executable path.
    pub args: Vec<String>,
    /// Working directory relative to the layer root, or the `to measure` marker.
    pub cwd: String,
    /// Variables that name folders, set for the start unless the player has them set.
    #[serde(default)]
    pub env: BTreeMap<String, FolderSpec>,
}

/// Capability flags backed by the spike runs.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LayerCapabilities {
    /// Whether the layer's own mods loader exists and loaded our probe/`sixm-client.dll`.
    pub mods_loader: bool,
    /// Whether `LARP_HOST_NAME` renamed the main module during the mod loads.
    pub host_name_window: bool,
}

/// Launcher support verdict for a layer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SupportSpec {
    /// Whether the launcher may install into this layer.
    pub state: SupportState,
    /// Why the layer is unsupported, when it is.
    #[serde(default)]
    pub reason: Option<String>,
}

/// Support states shipped in the profiles.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SupportState {
    /// The launcher can install and start the layer.
    Supported,
    /// Detection still names the layer, but install/start is refused.
    Unsupported,
}
