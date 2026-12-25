//! Keeps the server on the master list if its operator wants it there, on a thread of its own: no
//! request ever waits on the simulation, and no tick on a request.

use std::sync::mpsc::{Receiver, RecvTimeoutError, Sender, channel};
use std::thread::JoinHandle;
use std::time::Duration;

use sixm_security::Gate;
use sixm_security::listing::ServerStatus;
use sixm_security::services::{Change, ListedServer, ServicesClient};

/// A server that is on the master list, or tries to be, until this is dropped.
pub struct Listing {
    stop: Option<Sender<()>>,
    thread: Option<JoinHandle<()>>,
}

impl Listing {
    /// Registers `server` now and says every interval that it is still there. `gate` gets the keys
    /// the services sign with by then.
    pub fn spawn(
        server: ListedServer,
        status: impl Fn() -> ServerStatus + Send + 'static,
        gate: Gate,
    ) -> std::io::Result<Self> {
        let (stop, stopped) = channel();
        let thread = std::thread::Builder::new()
            .name("listing".to_owned())
            .spawn(move || run(server, &status, &gate, &stopped))?;
        Ok(Self {
            stop: Some(stop),
            thread: Some(thread),
        })
    }
}

/// Asks for the keys the services sign with, for a server that is not on their list, as often as a
/// heartbeat brings them to one that is: a new key signs at once, and one that leaked has to go.
/// Without an answer, the ones it has go on counting. Until the first answer it has none, and nobody
/// can join with an account.
pub fn follow_keys(services: ServicesClient, gate: Gate) -> std::io::Result<()> {
    const EVERY: Duration = Duration::from_secs(30);
    let thread = std::thread::Builder::new().name("keys".to_owned());
    let follow = move || {
        // Only a change is worth a line.
        let mut answered = None;
        loop {
            match services.signing_keys() {
                Ok(keys) => {
                    gate.trust(keys);
                    if answered != Some(true) {
                        tracing::info!("the keys that sign join tickets are known");
                    }
                    answered = Some(true);
                }
                Err(error) => {
                    if answered != Some(false) {
                        tracing::warn!(%error, "no news of the keys that sign join tickets");
                    }
                    answered = Some(false);
                }
            }
            std::thread::sleep(EVERY);
        }
    };
    thread.spawn(follow).map(drop)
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
