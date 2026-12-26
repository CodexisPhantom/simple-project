//! The one error type of `sixm-resources`.

use std::path::PathBuf;

use thiserror::Error;

/// Errors returned by fallible `sixm-resources` operations.
#[derive(Debug, Error)]
pub enum Error {
    /// An underlying I/O operation failed.
    #[error("io error: {0}")]
    Io(#[from] std::io::Error),
    /// Reading a package file failed.
    #[error("failed to read {path}: {source}")]
    ReadFile {
        /// The file that could not be read.
        path: PathBuf,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// `resource.toml` is not valid TOML.
    #[error("invalid manifest syntax (key manifest): {message}")]
    ManifestSyntax {
        /// The TOML parser's message.
        message: String,
    },
    /// `resource.toml` is larger than the manifest cap.
    #[error("manifest is {size} bytes, over the {max}-byte cap (key manifest)")]
    ManifestTooLarge {
        /// Actual size in bytes.
        size: usize,
        /// Maximum allowed size in bytes.
        max: usize,
    },
    /// A table contains a key the schema does not define.
    #[error("unknown key {key}: {reason}")]
    UnknownKey {
        /// The offending key.
        key: String,
        /// Where the key was found.
        reason: String,
    },
    /// A manifest field failed validation.
    #[error("invalid manifest key {key}: {reason}")]
    Manifest {
        /// The offending key.
        key: String,
        /// Why the field is invalid.
        reason: String,
    },
    /// A package path is not a canonical relative path inside the package.
    #[error("invalid package path {path}: {reason}")]
    InvalidPath {
        /// The offending path.
        path: String,
        /// Why the path is invalid.
        reason: String,
    },
    /// The canonical entry list names the same path twice.
    #[error("duplicate package entry {path}")]
    DuplicateEntry {
        /// The duplicated path.
        path: String,
    },
    /// A package entry is a symbolic link or other link.
    #[error("package entry {path} is a link, links are not allowed")]
    LinkNotAllowed {
        /// The offending path.
        path: String,
    },
    /// A package entry is not a regular file.
    #[error("package entry {path} is not a regular file")]
    NotAFile {
        /// The offending path.
        path: String,
    },
    /// A package root is not a directory.
    #[error("package root {path} is not a directory")]
    NotADirectory {
        /// The offending path.
        path: String,
    },
    /// A package file is larger than the configured file cap.
    #[error("file {path} is {size} bytes, over the {max}-byte cap")]
    FileTooLarge {
        /// The offending path.
        path: String,
        /// Actual size in bytes.
        size: u64,
        /// Maximum allowed size in bytes.
        max: u64,
    },
    /// The package is larger than the configured package cap.
    #[error("package is {size} bytes, over the {max}-byte cap")]
    PackageTooLarge {
        /// Actual total size in bytes.
        size: u64,
        /// Maximum allowed size in bytes.
        max: u64,
    },
    /// A file is not a package archive.
    #[error("not a .sixm archive: {reason}")]
    Archive {
        /// What is wrong with it.
        reason: String,
    },
    /// A package is not the one its signature is for.
    #[error("{reason} (expected digest {expected}, actual digest {actual})")]
    Signature {
        /// What does not match.
        reason: String,
        /// The digest of the files that were signed, in hexadecimal.
        expected: String,
        /// The digest of the package.
        actual: String,
    },
    /// A file is not the one the package was loaded with.
    #[error("{path} changed since the package was read")]
    ChangedOnDisk {
        /// The file inside the package.
        path: String,
    },
    /// Two folders of the store hold the same version of a resource.
    #[error("{package} is installed twice; only one of the folders is used")]
    InstalledTwice {
        /// Its name and version.
        package: String,
    },
    /// The trust policy does not let a package start.
    #[error("{package} may not start: {reason}")]
    NotTrusted {
        /// Its name and version.
        package: String,
        /// What the policy says.
        reason: String,
    },
    /// A resource asks for more than the operator allows.
    #[error(
        "[limits] {field} = {asked} is above the cap of {cap}. server.toml can allow it:\n\
         [resources]\nmax_{field} = {asked}"
    )]
    LimitAboveCap {
        /// The key in `[limits]`.
        field: &'static str,
        /// What the manifest says.
        asked: f64,
        /// The most this server allows.
        cap: f64,
    },
    /// A resource or its definition files could not be written.
    #[error("{path}: {reason}")]
    Scaffold {
        /// The file or folder.
        path: PathBuf,
        /// What is in the way.
        reason: String,
    },
    /// The package contains more files than the configured cap.
    #[error("package has {count} files, over the {max}-file cap")]
    TooManyFiles {
        /// Actual file count.
        count: usize,
        /// Maximum allowed file count.
        max: usize,
    },
}

/// The result type used by fallible `sixm-resources` operations.
pub type Result<T> = std::result::Result<T, Error>;
