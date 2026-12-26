//! What a script sees of the convars, and what it may change (scripting.md §10.6).

use sixm_resources::{ConvarError, ConvarSet};
use sixm_security::capability::{Capability, CapabilitySet, Side};
use thiserror::Error;

use crate::call::Caller;
use crate::generated::types::{ErrorKind as HostErrorKind, HostError};

/// Why a script could not write a convar.
#[derive(Debug, PartialEq, Eq, Error)]
pub enum Error {
    /// The resource was not granted `convar.write`, or it is a client script.
    #[error(transparent)]
    Denied(#[from] sixm_security::Error),
    /// The name or the value cannot be one, or there are too many convars.
    #[error(transparent)]
    Convar(#[from] ConvarError),
}

/// The convar functions of one resource.
///
/// On the server a script reads every convar that is not secret, and the ones it wrote itself;
/// `convar.read` adds the secret ones. On a client it reads the replicated ones.
#[derive(Clone, Copy, Debug)]
pub struct ConvarView<'a> {
    /// The resource the script belongs to.
    pub resource: &'a str,
    /// Where the script runs.
    pub side: Side,
    /// The effective set of the resource.
    pub capabilities: &'a CapabilitySet,
}

/// What a script is told.
impl From<Error> for HostError {
    fn from(error: Error) -> Self {
        let kind = match &error {
            Error::Denied(_) => HostErrorKind::CapabilityDenied,
            Error::Convar(ConvarError::TooMany | ConvarError::TooManyReplicated) => {
                HostErrorKind::BudgetExceeded
            }
            Error::Convar(_) => HostErrorKind::InvalidArgument,
        };
        Self::new(kind, error.to_string())
    }
}

impl<'a> ConvarView<'a> {
    /// The view of who calls a function of the host.
    pub fn of(caller: &'a Caller) -> Self {
        Self {
            resource: caller.resource().as_str(),
            side: caller.side(),
            capabilities: caller.capabilities(),
        }
    }

    /// `GetConvar`. A convar the script may not see looks like one that is not set: saying more
    /// would tell which secrets there are.
    pub fn get<'c>(&self, convars: &'c ConvarSet, name: &str) -> Option<&'c str> {
        let visible = match self.side {
            Side::Client => convars.is_replicated(name),
            Side::Server => {
                !convars.is_secret(name)
                    || convars.author(name) == Some(self.resource)
                    || self.capabilities.grants(Capability::ConvarRead)
            }
        };
        if visible { convars.get(name) } else { None }
    }

    /// `GetConvarInt`: `default` when the convar is not there or not a whole number.
    pub fn get_int(&self, convars: &ConvarSet, name: &str, default: i64) -> i64 {
        let value = self.get(convars, name);
        value
            .and_then(|value| value.trim().parse().ok())
            .unwrap_or(default)
    }

    /// `SetConvar`: the value stays on the server.
    pub fn set(&self, convars: &mut ConvarSet, name: &str, value: &str) -> Result<(), Error> {
        self.write(convars, name, value, false)
    }

    /// `SetConvarReplicated`: clients get the value, unless the convar is secret.
    pub fn set_replicated(
        &self,
        convars: &mut ConvarSet,
        name: &str,
        value: &str,
    ) -> Result<(), Error> {
        self.write(convars, name, value, true)
    }

    fn write(
        &self,
        convars: &mut ConvarSet,
        name: &str,
        value: &str,
        replicated: bool,
    ) -> Result<(), Error> {
        if self.side == Side::Client {
            // No grant changes that (scripting.md §5).
            return Err(sixm_security::Error::CapabilityDenied(Capability::ConvarWrite).into());
        }
        self.capabilities.check(Capability::ConvarWrite)?;
        Ok(convars.set(name, value, replicated, Some(self.resource))?)
    }
}
