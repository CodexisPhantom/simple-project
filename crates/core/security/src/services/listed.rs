//! A server that keeps itself on the master list (services.md §6).
//!
//! [`ListedServer::beat`] sends one message and says how long to wait for the next one. It neither
//! sleeps nor logs: the server does both, away from its simulation thread.

use std::fmt;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use super::client::{ServicesClient, ServicesError};
use crate::key::PublicKeySet;
use crate::license::LicenseFile;
use crate::listing::{Delist, Heartbeat, LicenseState, Registration, ServerStatus};

/// The waits after the first failures in a row. After them it is every interval.
const RETRY_WAITS: [Duration; 2] = [Duration::from_secs(5), Duration::from_secs(15)];
/// The interval until the services name one.
const FIRST_INTERVAL: Duration = Duration::from_secs(30);
/// What the services may ask for, in seconds: a wrong answer must not make a server flood them, or
/// forget them.
const INTERVAL_SECS: std::ops::RangeInclusive<u16> = 5..=600;

/// Why a license is over for a server that runs.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LicenseEnd {
    /// It was taken back.
    Revoked,
    /// Its year is over.
    Expired,
    /// It was over before, or another server has it now.
    Inactive,
}

impl fmt::Display for LicenseEnd {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Revoked => "the license was revoked",
            Self::Expired => "the license has expired",
            Self::Inactive => "the license is not active for the key of this server",
        })
    }
}

/// What is different since the last message. There is none while nothing changes, so each is worth
/// one line in the log.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Change {
    /// The server is on the list.
    Listed,
    /// It is not, or will not be for long. It goes on trying.
    Failing(ServicesError),
    /// It never will be again with this license. There is no next message.
    Ended(LicenseEnd),
}

/// What came of one message.
#[derive(Debug)]
pub struct Beat {
    /// How long to wait before the next one.
    pub wait: Duration,
    /// What is different now.
    pub change: Option<Change>,
    /// The keys the services sign with now, if they said so.
    pub keys: Option<PublicKeySet>,
}

/// How often to try, counted in failures since the last success.
#[derive(Debug, Default)]
pub(super) struct Retry(usize);

impl Retry {
    pub(super) fn after_success(&mut self) {
        self.0 = 0;
    }

    pub(super) fn after_failure(&mut self, interval: Duration) -> Duration {
        let wait = RETRY_WAITS.get(self.0).copied().unwrap_or(interval);
        self.0 += 1;
        wait
    }
}

enum Problem {
    License(LicenseEnd),
    Services(ServicesError),
}

impl From<ServicesError> for Problem {
    fn from(error: ServicesError) -> Self {
        match &error {
            ServicesError::Refused { code, .. } if code == "license_inactive" => {
                Self::License(LicenseEnd::Inactive)
            }
            _ => Self::Services(error),
        }
    }
}

/// The place of one server on the master list.
#[derive(Debug)]
pub struct ListedServer {
    client: ServicesClient,
    license: LicenseFile,
    name: String,
    /// Set once it is registered.
    server_id: Option<u128>,
    sequence: u64,
    interval: Duration,
    retry: Retry,
    is_listed: Option<bool>,
}

impl ListedServer {
    /// A server that is called `name` in the browser. Nothing is sent yet.
    pub fn new(client: ServicesClient, license: LicenseFile, name: String) -> Self {
        Self {
            client,
            license,
            name,
            server_id: None,
            sequence: 0,
            interval: FIRST_INTERVAL,
            retry: Retry::default(),
            is_listed: None,
        }
    }

    /// Registers, or says that the server is still there.
    pub fn beat(&mut self, status: &ServerStatus) -> Beat {
        let sent = match self.server_id {
            Some(server_id) => self.heartbeat(server_id, status),
            None => self.register(status).map(|()| None),
        };
        match sent {
            Ok(keys) => {
                self.retry.after_success();
                let was_listed = self.is_listed.replace(true);
                Beat {
                    wait: self.interval,
                    change: (was_listed != Some(true)).then_some(Change::Listed),
                    keys,
                }
            }
            Err(Problem::License(end)) => Beat {
                wait: self.interval,
                change: Some(Change::Ended(end)),
                keys: None,
            },
            Err(Problem::Services(error)) => {
                let asked = match &error {
                    ServicesError::Refused { retry_after, .. } => *retry_after,
                    _ => None,
                };
                let wait = self.retry.after_failure(self.interval);
                let longest = Duration::from_secs((*INTERVAL_SECS.end()).into());
                let was_listed = self.is_listed.replace(false);
                Beat {
                    wait: wait.max(asked.unwrap_or_default().min(longest)),
                    change: (was_listed != Some(false)).then_some(Change::Failing(error)),
                    keys: None,
                }
            }
        }
    }

    /// Takes the server off the list, if it is on it. It does not wait for the sweep of the services,
    /// which would show a server that is gone for up to 105 seconds.
    pub fn delist(&mut self) -> Result<(), ServicesError> {
        let Some(server_id) = self.server_id.take() else {
            return Ok(());
        };
        let sequence = self.next_sequence();
        let message = Delist {
            server_id,
            sequence,
        };
        self.client.delist(&self.license.identity, &message)
    }

    fn register(&mut self, status: &ServerStatus) -> Result<(), Problem> {
        let message = Registration {
            sequence: self.next_sequence(),
            certificate: self.license.certificate,
            server_key: *self.license.identity.public_key().as_bytes(),
            name: self.name.clone(),
            info: "{}".to_owned(),
            status: status.clone(),
        };
        let registered = self
            .client
            .register_server(&self.license.identity, &message)?;
        self.server_id = Some(registered.server_id);
        self.set_interval(registered.next_interval_s);
        Ok(())
    }

    fn heartbeat(
        &mut self,
        server_id: u128,
        status: &ServerStatus,
    ) -> Result<Option<PublicKeySet>, Problem> {
        let message = Heartbeat {
            server_id,
            sequence: self.next_sequence(),
            status: status.clone(),
        };
        let ack = match self.client.heartbeat(&self.license.identity, &message) {
            Ok(ack) => ack,
            Err(ServicesError::Refused { status: 404, .. }) => {
                return self.register(status).map(|()| None);
            }
            Err(error) => return Err(error.into()),
        };
        match ack.license {
            LicenseState::Active => {}
            LicenseState::Expired => return Err(Problem::License(LicenseEnd::Expired)),
            LicenseState::Revoked => return Err(Problem::License(LicenseEnd::Revoked)),
        }
        self.set_interval(ack.next_interval_s);
        // The services were away, or did not hear this server for 90 s.
        if !ack.listed {
            self.register(status)?;
        }
        Ok(ack.signing_keys.and_then(|list| list.key_set().ok()))
    }

    fn set_interval(&mut self, secs: u16) {
        let secs = secs.clamp(*INTERVAL_SECS.start(), *INTERVAL_SECS.end());
        self.interval = Duration::from_secs(secs.into());
    }

    /// The time in ms: above everything this server sent before it was started. It goes up by one
    /// when the clock does not.
    fn next_sequence(&mut self) -> u64 {
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let now_ms = u64::try_from(now.unwrap_or_default().as_millis()).unwrap_or(u64::MAX);
        self.sequence = now_ms.max(self.sequence.saturating_add(1));
        self.sequence
    }
}
