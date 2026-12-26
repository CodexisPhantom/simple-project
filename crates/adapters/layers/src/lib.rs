//! Layer layout facts and detection: where each supported compatibility layer keeps its files and
//! how an install folder is recognised.
//!
//! # Owns
//! The profile schema (`data/layers/*.toml`), embedded profile loading, resolution of the declared
//! mods folders and install folder against an injected [`locate::Environment`], and fingerprint
//! scoring with the one-unique-match rule (ADR-0026, M1-011 spike 11), also of a layer that was found
//! before. The version of the settings file ([`config`]). Which copy of the client the
//! loader of a layer picks ([`shadow`]). The two files the launcher and the client exchange through a
//! layer: the launch file ([`handoff`], both sides) and the launcher's view of the status file
//! ([`status`]) with what it means for a start ([`mod@outcome`]), and the server address they carry
//! ([`target`]). Which update manifests are trusted, and what is in them ([`mod@manifest`]).
//!
//! With the feature `install`, which only the launcher turns on: putting the client DLL into a mods
//! folder (`install`) while the layer does not run (`process`), getting updates (`update`) and the
//! browser bundle (`cef`), how the layer is started (`start`) and where its Proton prefix is (`proton`),
//! `sixm://` links (`links`), the copies of the saves of the game (`saves`), where the token of the player is (`credentials`), and the diagnostics report (`report`) without secrets (`privacy`).
//!
//! # Must not
//! Start processes, load DLLs, or without `install` write any file but the launch file. Know how a
//! layer loads or runs SixM; that loading contract stays in `sixm-host`. Depend on `crates/core/`
//! adapters or apps (layering rule 1).
//!
//! # Depends on
//! `sixm-proto` for the default port and `sixm-security` for signatures; `base64`, `serde`, `serde_json`, `toml`, `semver`, `time`, `uuid`,
//! `tracing`, `thiserror` and `sha2`; `zip`, `windows-sys` and on Linux `zbus` with `install`. Every module builds on
//! every system (ADR-0026).
//!
//! # Entry points
//! [`profile`], [`all_profiles`], [`load_profile`], [`load_profiles`], [`LayerProfile`],
//! [`LayerId`], [`locate::resolve_folders`], [`locate::exe_candidates`], [`detect::detect`],
//! [`detect::revalidate`], [`detect::candidate_roots`], [`config::migrate`], [`scan::scan`],
//! [`shadow::scan`], [`handoff::write_pending`], [`handoff::consume`], [`status::read`], [`status::watch`],
//! [`manifest::verify`] and [`ConnectTarget`].
// Only the Windows calls of the launcher side need it.
#![deny(unsafe_code)]

#[cfg(feature = "install")]
pub mod cef;
pub mod channel;
pub mod config;
#[cfg(feature = "install")]
pub mod credentials;
pub mod detect;
pub mod digest;
pub mod error;
pub mod handoff;
#[cfg(feature = "install")]
pub mod install;
pub mod layer;
#[cfg(feature = "install")]
pub mod links;
pub mod locate;
pub mod manifest;
pub mod outcome;
#[cfg(feature = "install")]
mod own;
#[cfg(feature = "install")]
pub mod package;
pub mod pe;
#[cfg(feature = "install")]
mod platform;
#[cfg(feature = "install")]
pub mod privacy;
#[cfg(feature = "install")]
pub mod process;
pub mod profile;
#[cfg(feature = "install")]
pub mod proton;
#[cfg(feature = "install")]
pub mod report;
pub mod revocation;
#[cfg(feature = "install")]
pub mod saves;
pub mod scan;
pub mod shadow;
#[cfg(feature = "install")]
pub mod start;
pub mod status;
pub mod target;
#[cfg(feature = "install")]
pub mod update;

pub use channel::Channel;
pub use detect::{Detection, FingerprintDigest, LayerRecord, Revalidation, UnknownReason};
pub use digest::FileDigest;
pub use error::{Error, Result};
pub use handoff::{LaunchRequest, Ticket};
#[cfg(feature = "install")]
pub use install::{Download, InstallPlan, Installed, Removed};
pub use layer::{
    ClientFiles, DisableEnv, Evidence, Executables, Fingerprint, FolderKind, FolderSpec,
    GAME_EXE_PLACEHOLDER, LayerCapabilities, LayerId, LayerProfile, ModsSpec, PROFILE_SCHEMA,
    SavesSpec, StartSpec, SupportSpec, SupportState, TO_MEASURE,
};
pub use locate::{Environment, ModsFolders, exe_candidates, find_executable, resolve_folders};
pub use manifest::Manifest;
pub use outcome::{Launch, Outcome};
#[cfg(feature = "install")]
pub use own::own_log;
pub use profile::{all_profiles, load_profile, load_profiles, override_dir, parse_profile};
pub use scan::{Scan, ScanLimits};
pub use shadow::Shadowing;
pub use status::Status;
pub use target::{AddressError, ConnectOrigin, ConnectTarget};
