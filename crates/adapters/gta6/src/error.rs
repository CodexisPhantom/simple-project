//! The one error type of `sixm-gta6`.

use std::path::PathBuf;

use thiserror::Error;

/// Errors returned by image parsing, build identity, build data and the native scan.
#[derive(Debug, Error)]
pub enum Error {
    /// A read range lies outside the mapped image.
    #[error("image range {offset:#x}+{len:#x} is outside the {size:#x}-byte image")]
    ImageRange {
        /// Offset from the image base.
        offset: usize,
        /// Requested byte length.
        len: usize,
        /// Size of the mapped image.
        size: usize,
    },
    /// The mapped bytes are not a supported 64-bit PE image.
    #[error("invalid PE image: {reason}")]
    InvalidImage {
        /// What failed validation.
        reason: &'static str,
    },
    /// The image has no usable CodeView record.
    #[error("image has no CodeView RSDS record")]
    MissingCodeView,
    /// A required build-data field is still `to measure`.
    #[error("build data field `{field}` is still `to measure`")]
    ToMeasure {
        /// Dotted field name.
        field: String,
    },
    /// A build-data field is missing or has the wrong shape.
    #[error("build data field `{field}` is invalid: {reason}")]
    InvalidField {
        /// Dotted field name.
        field: String,
        /// What failed validation.
        reason: String,
    },
    /// A build-data file of the developer folder cannot be read.
    #[error("cannot read {}: {source}", path.display())]
    BuildFile {
        /// The file.
        path: PathBuf,
        /// What went wrong.
        source: std::io::Error,
    },
    /// The build-data schema version is not understood.
    #[error("unsupported build data schema {found} (expected {expected})")]
    UnknownSchema {
        /// Schema found in the file.
        found: u64,
        /// Schema this crate understands.
        expected: u64,
    },
    /// The build-data `id` does not equal the identity stem.
    #[error("build data id `{id}` does not match identity stem `{stem}`")]
    IdMismatch {
        /// `id` from the file.
        id: String,
        /// Stem computed from `[identity]`.
        stem: String,
    },
    /// No embedded build data matches the computed build id.
    #[error("unknown build {build}; known builds: {known}")]
    UnknownBuild {
        /// Computed `<timestamp>-<hash16>` stem.
        build: String,
        /// Builds the crate knows.
        known: String,
    },
    /// The scan found too few natives: its constants do not fit this image.
    #[error("the scan bound {bound} natives, fewer than the {minimum} this build needs")]
    ScanIncomplete {
        /// Natives that were found.
        bound: usize,
        /// `[scan] min_bound_natives`.
        minimum: usize,
    },
    /// A native without which the client cannot run was not found.
    #[error("the native {native} was not found in the image")]
    RequiredNativeMissing {
        /// Its name.
        native: String,
    },
    /// This build does not have the native, or nobody measured which one it is.
    #[error("not in this build: {native}")]
    NotInBuild {
        /// Name of the native or of the slot, never an id.
        native: &'static str,
    },
    /// A native was called with another number of argument cells than it takes.
    #[error("{native} takes {expected} argument cells, not {found}")]
    ArgCells {
        /// Name or purpose of the native.
        native: &'static str,
        /// What the build data says.
        expected: usize,
        /// What it was called with.
        found: usize,
    },
    /// The build data and the client disagree on what a native returns.
    #[error("the client reads {expected} return cells of {native}, which has {found}")]
    ReturnCells {
        /// Name of the native.
        native: &'static str,
        /// What the client reads.
        expected: usize,
        /// What the build data says.
        found: usize,
    },
    /// A native was called while no tick of SixM runs on this thread.
    #[error("not on the script thread of the game")]
    NotOnScriptThread,
    /// Memory of the game that cannot be read.
    #[error("{len} bytes at {at:#x} cannot be read")]
    BadRead {
        /// The address.
        at: usize,
        /// How many bytes were wanted.
        len: usize,
    },
    /// The game did not load a model in time.
    #[error("the model did not load")]
    ModelNotLoaded,
    /// The script program that runs the tick cannot create this kind of entity.
    #[error("the running script program has no task type for this")]
    NoTaskType,
    /// A create native returned nothing that can be held.
    #[error("the game gave no task that can be held")]
    NoTask,
    /// The task of a create native ended with an error, or without an entity.
    #[error("the game refused to create it")]
    SpawnRefused,
    /// The game says it created an entity that is nowhere.
    #[error("the new entity is not in the world")]
    NotInWorld,
    /// No script program of the game runs on this thread.
    #[error("no script program runs on this thread")]
    NoProgram,
}

/// What the core crates get to know. Only the names of natives go with it.
impl From<Error> for sixm_game_api::Error {
    fn from(error: Error) -> Self {
        match error {
            Error::NotInBuild { native }
            | Error::ArgCells { native, .. }
            | Error::ReturnCells { native, .. } => Self::NotInBuild { native },
            Error::NotOnScriptThread => Self::NotReady("the script thread of the game"),
            _ => Self::NotReady("the script program of the game"),
        }
    }
}

/// The result type used by `sixm-gta6`.
pub type Result<T> = std::result::Result<T, Error>;
