//! Resource packages, `resource.toml` manifests, package digests and package path rules.
//!
//! # Owns
//! The declarative `resource.toml` model and its validation ([`manifest`]), the package digest and
//! canonical path rules ([`package::digest`]), loading a package from a directory and resolving its
//! file list ([`package::loader`]), the store roots, size caps and trust policy path ([`config`]),
//! `server.toml` with the convars it sets, package signatures ([`signature`]) and the operator's
//! trust policy ([`trust`]), what is installed ([`store`]), what starts before what ([`order`]) and
//! which resources run ([`lifecycle`]), what resources keep across restarts ([`kvp`]), the `.sixm`
//! archive ([`bundle`]), and what the CLI does with a resource in the making ([`mod@lint`],
//! [`mod@scaffold`]), and the way of a package to a client: what a server offers ([`transfer`]),
//! how a client gets it ([`mod@fetch`]) and keeps it ([`store::cache`]).
//!
//! # Must not
//! Execute code from a package (a [`Backend`] does), read a path outside the package root, follow links, or accept an
//! unknown manifest key. Depend on `crates/adapters/` or `apps/` (layering rule 1). Use `unsafe`.
//!
//! # Depends on
//! `base64`, `camino`, `semver`, `serde` for `server.toml`, `serde_json` for the settings of an editor, `sha2`, `thiserror`, `toml` and `tracing`, `sixm-telemetry` for its clock, and
//! `sixm-security` for the event
//! schemas a manifest's declarations turn into ([`EventDecl::declaration`]), the grants of
//! `server.toml`, and the keys and signatures of publishers.
//!
//! # Entry points
//! [`Config`], [`Error`]/[`Result`], [`Manifest`], [`ResourceName`], [`Capability`], [`SchemaType`],
//! [`ResourcePackage`], [`PackageRoot`], [`PackageFile`], [`load_dir`], [`load_dir_with_config`],
//! [`package::digest`], [`package::loader`], [`parse_server_toml`], [`ServerConfig`],
//! [`ConvarSet`], [`PackageSignature`], [`TrustPolicy`], [`Store`], [`Lifecycle`], [`KvpStore`],
//! [`pack`], [`read_archive`], [`lint()`], [`scaffold()`] and [`install_types`].
#![forbid(unsafe_code)]

pub mod bundle;
pub mod config;
pub mod error;
pub mod fetch;
pub mod kvp;
pub mod lifecycle;
pub mod lint;
pub mod manifest;
pub mod order;
pub mod package;
pub mod scaffold;
pub mod signature;
pub mod store;
pub mod transfer;
pub mod trust;
pub mod watch;

pub use bundle::{archive_of, load_archive, pack, read_archive, sign};
pub use config::Config;
pub use config::convar::{ConvarError, ConvarSet};
pub use config::server_toml::{ConfigError, ServerConfig, parse_server_toml};
pub use error::{Error, Result};
pub use fetch::{ClientPackage, Fetched, Session, fetch};
pub use kvp::{KvpError, KvpLimits, KvpStore};
pub use lifecycle::{Backend, Change, Lifecycle, LifecycleError, Policy, Reload, ResourceState};
pub use lint::{Finding, Level, lint};
pub use manifest::schema::{
    MAX_ENUM_LITERALS, MAX_FIELD_NAME_BYTES, MAX_LIST_ELEMENTS, MAX_PAYLOAD_BYTES,
    MAX_PAYLOAD_FIELDS, MAX_SCHEMA_DEPTH,
};
pub use manifest::{
    CAPABILITY_NAMES, Capability, CommandDecl, DEFAULT_THREADS, DependencyReq, Direction,
    EventDecl, ExportDecl, LimitCaps, Limits, MANIFEST_VERSION, MAX_CAPABILITIES, MAX_COMMANDS,
    MAX_EVENTS, MAX_EXPORTS, MAX_MANIFEST_BYTES, MAX_SCRIPT_ENTRIES, Manifest, ResourceName,
    SchemaType, Side, UiDirection, UiMessage,
};
pub use package::digest::{
    Digest, Entry, MANIFEST_ENTRY_PATH, canonical_entry_list, canonicalize_path, digest_entries,
    digest_package, hex_encode, leaf, read_entry, sha256,
};
pub use package::loader::{load_dir, load_dir_with_config};
pub use package::{PackageFile, PackageRoot, ResourcePackage};
pub use scaffold::{Template, install_types, scaffold};
pub use signature::{PackageSignature, read_signing_key};
pub use store::{Cache, Installed, Store, Unusable};
pub use transfer::{Advert, Failure, NotOffered, Offer, Reason, Uploads};
pub use trust::{ClientTrust, Tier, TrustPolicy, Trusted, lines_for_operator};
pub use watch::Watcher;
