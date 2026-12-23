//! Keeps the server on the master list, on a thread of its own: no request ever waits on the
//! simulation, and no tick on a request.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;

use sixm_proto::PROTOCOL;
use sixm_proto::version::encode_version;
use sixm_security::Gate;
use sixm_security::listing::ServerStatus;
use sixm_security::services::{Change, ListedServer};

use crate::config::ServicesSettings;

/// A server that is on the master list, or tries to be, until this is dropped.
pub struct Listing {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Listing {
    /// Registers `server` now and says every interval that it is still there. When its license ends,
    /// `gate` goes on in developer mode with `max_players`.
    pub fn spawn(
        server: ListedServer,
        status: impl Fn() -> ServerStatus + Send + 'static,
        gate: Gate,
        max_players: u16,
    ) -> std::io::Result<Self> {
        let (stop, stopped) = channel();
        let thread = std::thread::Builder::new()
            .name("listing".to_owned())
            .spawn(move || run(server, &status, &gate, max_players, &stopped))?;
        Ok(Self {
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}

impl Drop for Listing {
    /// Leaves the list, for at most the time of two requests.
    fn drop(&mut self) {
        drop(self.stop.take());
        if let Some(thread) = self.thread.take() {
            let _ = thread.join();
        }
    }
}

fn run(
    mut server: ListedServer,
    status: &impl Fn() -> ServerStatus,
    gate: &Gate,
    max_players: u16,
    stopped: &Receiver<()>,
) {
    loop {
        let beat = server.beat(&status());
        if let Some(keys) = beat.keys {
            gate.trust(keys);
        }
        match beat.change {
            Some(Change::Listed) => tracing::info!("on the master list"),
            Some(Change::Failing(error)) => {
                tracing::warn!(%error, "not on the master list; trying again, and players may join");
            }
            Some(Change::Ended(end)) => {
                gate.end_license(max_players);
                let capacity = gate.policy().capacity();
                tracing::error!(
                    players = status().players_online,
                    ?capacity,
                    "{end}: off the master list and in developer mode; who plays stays"
                );
                break;
            }
            None => {}
        }
        if stopped.recv_timeout(beat.wait) != Err(RecvTimeoutError::Timeout) {
            break;
        }
    }
    if let Err(error) = server.delist() {
        tracing::debug!(%error, "the services take the server off the list on their own");
    }
}

/// What the browser shows, with nobody on the server. `None` as long as the operator did not say
/// under which name and address.
pub fn row(
    settings: &ServicesSettings,
    capacity: Option<u32>,
    tick_hz: u16,
) -> Option<(String, ServerStatus)> {
    let status = ServerStatus {
        players_online: 0,
        max_players: capacity.map_or(0, |limit| u16::try_from(limit).unwrap_or(u16::MAX)),
        tick_rate: u8::try_from(tick_hz).unwrap_or(u8::MAX),
        protocol_version: encode_version(PROTOCOL),
        address: settings.address.clone()?,
        region: settings.region.clone(),
        tags: settings.tags.clone(),
    };
    Some((settings.name.clone()?, status))
}
