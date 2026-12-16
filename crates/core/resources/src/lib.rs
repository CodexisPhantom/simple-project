//! Resource packages, `resource.toml` manifests, package digests and package path rules.
//!
//! # Owns
//! The declarative `resource.toml` model and its validation ([`manifest`]), the package digest and
//! canonical path rules ([`package::digest`]), loading a package from a directory and resolving its
//! file list ([`package::loader`]), and the store roots, size caps and trust policy path
//! ([`config`]). This is M6-003; signing/trust, the dependency graph/lifecycle, `server.cfg`,
//! `lint`/`pack`/`scaffold` and transfer download belong to later issues.
//!
//! # Must not
//! Execute code from a package, read a path outside the package root, follow links, or accept an
//! unknown manifest key. Depend on `crates/adapters/` or `apps/` (layering rule 1). Use `unsafe`.
//!
//! # Depends on
//! `camino`, `semver`, `sha2`, `thiserror` and `toml`. (`sixm-security`'s capability type lands
//! with M6-019; manifest capability names are validated here until that crate exists.)
//!
//! # Entry points
//! [`Config`], [`Error`]/[`Result`], [`Manifest`], [`ResourceName`], [`Capability`], [`SchemaType`],
//! [`ResourcePackage`], [`PackageRoot`], [`PackageFile`], [`load_dir`], [`load_dir_with_config`],
//! [`package::digest`] and [`package::loader`].
#![forbid(unsafe_code)]

pub mod config;
pub mod error;
pub mod manifest;
pub mod package;

pub use config::Config;
pub use error::{Error, Result};
pub use manifest::schema::{
    MAX_ENUM_LITERALS, MAX_FIELD_NAME_BYTES, MAX_LIST_ELEMENTS, MAX_PAYLOAD_BYTES,
    MAX_PAYLOAD_FIELDS, MAX_SCHEMA_DEPTH,
};
pub use manifest::{
    CAPABILITY_NAMES, Capability, CommandDecl, DependencyReq, Direction, EventDecl, ExportDecl,
    Limits, MANIFEST_VERSION, MAX_CAPABILITIES, MAX_COMMANDS, MAX_EVENTS, MAX_EXPORTS,
    MAX_MANIFEST_BYTES, MAX_SCRIPT_ENTRIES, Manifest, ResourceName, SchemaType, Side, UiDirection,
    UiMessage,
};
pub use package::digest::{
    Digest, Entry, MANIFEST_ENTRY_PATH, canonical_entry_list, canonicalize_path, digest_entries,
    digest_package, hex_encode, read_entry, sha256,
};
pub use package::loader::{load_dir, load_dir_with_config};
pub use package::{PackageFile, PackageRoot, ResourcePackage};
