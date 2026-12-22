//! Resource packages, `resource.toml` manifests, package digests and package path rules.
//!
//! # Owns
//! The declarative `resource.toml` model and its validation ([`manifest`]), the package digest and
//! canonical path rules ([`package::digest`]), loading a package from a directory and resolving its
//! file list ([`package::loader`]), the store roots, size caps and trust policy path ([`config`]),
//! `server.cfg` with the convars it sets, package signatures ([`signature`]) and the operator's
//! trust policy ([`trust`]). The dependency graph/lifecycle, archives, `lint`/`pack`/`scaffold` and
//! transfer download belong to later issues.
//!
//! # Must not
//! Execute code from a package, read a path outside the package root, follow links, or accept an
//! unknown manifest key. Depend on `crates/adapters/` or `apps/` (layering rule 1). Use `unsafe`.
//!
//! # Depends on
//! `base64`, `camino`, `semver`, `sha2`, `thiserror` and `toml`, and `sixm-security` for the event
//! schemas a manifest's declarations turn into ([`EventDecl::declaration`]), the grants of
//! `server.cfg`, and the keys and signatures of publishers.
//!
//! # Entry points
//! [`Config`], [`Error`]/[`Result`], [`Manifest`], [`ResourceName`], [`Capability`], [`SchemaType`],
//! [`ResourcePackage`], [`PackageRoot`], [`PackageFile`], [`load_dir`], [`load_dir_with_config`],
//! [`package::digest`], [`package::loader`], [`parse_server_cfg`], [`ServerConfig`],
//! [`ConvarSet`], [`PackageSignature`] and [`TrustPolicy`].
#![forbid(unsafe_code)]

pub mod config;
pub mod error;
pub mod manifest;
pub mod package;
pub mod signature;
pub mod trust;

pub use config::Config;
pub use config::convar::{ConvarError, ConvarSet};
pub use config::server_cfg::{ConfigError, ServerConfig, parse_server_cfg};
pub use error::{Error, Result};
pub use manifest::schema::{
    MAX_ENUM_LITERALS, MAX_FIELD_NAME_BYTES, MAX_LIST_ELEMENTS, MAX_PAYLOAD_BYTES,
    MAX_PAYLOAD_FIELDS, MAX_SCHEMA_DEPTH,
};
pub use manifest::{
    CAPABILITY_NAMES, Capability, CommandDecl, DependencyReq, Direction, EventDecl, ExportDecl,
    LimitCaps, Limits, MANIFEST_VERSION, MAX_CAPABILITIES, MAX_COMMANDS, MAX_EVENTS, MAX_EXPORTS,
    MAX_MANIFEST_BYTES, MAX_SCRIPT_ENTRIES, Manifest, ResourceName, SchemaType, Side, UiDirection,
    UiMessage,
};
pub use package::digest::{
    Digest, Entry, MANIFEST_ENTRY_PATH, canonical_entry_list, canonicalize_path, digest_entries,
    digest_package, hex_encode, read_entry, sha256,
};
pub use package::loader::{load_dir, load_dir_with_config};
pub use package::{PackageFile, PackageRoot, ResourcePackage};
pub use signature::PackageSignature;
pub use trust::{TrustPolicy, Trusted};
