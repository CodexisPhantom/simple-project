//! What goes wrong in a script, and in the host itself.

use std::fmt;
use std::sync::Arc;

use sixm_resources::ResourceName;
use sixm_security::capability::Side;
use sixm_security::{DeclarationError, ResourceId};

/// A failure of the host. What a script does wrong is a [`ScriptError`].
#[derive(Debug, thiserror::Error)]
pub enum Error {
    /// Lua could not make the state, or the limits do not even leave room for an empty one.
    #[error("no Lua state for resource `{resource}`: {source}")]
    State {
        /// The resource it was for.
        resource: ResourceName,
        /// What Lua said.
        source: mlua::Error,
    },
    /// The manifest declares something no script can be given.
    #[error(transparent)]
    Manifest(#[from] sixm_resources::Error),
    /// The arguments an export or a command declares break a limit.
    #[error("{of}: {why}")]
    Declaration {
        /// What declares them.
        of: String,
        /// Which limit.
        why: DeclarationError,
    },
    /// The net events a resource declares cannot be.
    #[error("resource `{resource}`: {source}")]
    Events {
        /// What declares them.
        resource: ResourceName,
        /// Which one, and why.
        source: Box<sixm_security::Error>,
    },
    /// A resource has a handler for an event of the other side, and does not receive it.
    #[error(
        "resource `{resource}` handles the net event `{event}` and never calls \
         RegisterNetEvent(\"{event}\")"
    )]
    Unregistered {
        /// Whose handler it is.
        resource: ResourceName,
        /// The event.
        event: String,
    },
    /// Nothing runs under this id.
    #[error("resource {} does not run", .0.0)]
    NotRunning(ResourceId),
    /// A script of a resource failed while the resource started.
    #[error(transparent)]
    Script(Box<ScriptError>),
}

/// The result of the host's own work.
pub type Result<T> = std::result::Result<T, Error>;

/// The rule a script ran into.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ErrorKind {
    /// An error of the script itself, also one that keeps it from being read.
    Runtime,
    /// It used up its CPU budget (`budget-exceeded`).
    Budget,
    /// Its state is full.
    MemoryLimit,
    /// It called something the sandbox refuses.
    Sandbox,
    /// Its resource was not granted the capability.
    CapabilityDenied,
    /// A payload does not fit its declaration.
    Schema,
}

/// A script that failed, where, and how it got there (scripting.md §7.4).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ScriptError {
    /// The resource the script belongs to.
    pub resource: ResourceName,
    /// Where it ran.
    pub side: Side,
    /// The file inside the package, such as `server/main.lua`. Empty when Lua did not say.
    pub file: Arc<str>,
    /// The line in it, or 0.
    pub line: u32,
    /// The rule it broke.
    pub kind: ErrorKind,
    /// What is wrong, without the place.
    pub message: String,
    /// The Lua traceback, one call per line.
    pub trace: String,
}

impl fmt::Display for ScriptError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let Self {
            resource,
            file,
            line,
            message,
            ..
        } = self;
        write!(f, "{resource}/{file}:{line}: {message}")
    }
}

impl std::error::Error for ScriptError {}
