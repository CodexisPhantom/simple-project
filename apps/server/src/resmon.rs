//! Streams what each resource costs to programs on this machine, on a developer's server
//! (scripting.md §7.5). `sixm resmon` is one.

use std::io::{self, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::thread;
use std::time::Duration;

use sixm_telemetry::console::Form;

use crate::resources::{Ask, Operator};

const EVERY: Duration = Duration::from_secs(1);
/// How long a reader may take for a look before it is let go.
const PATIENCE: Duration = Duration::from_millis(200);
/// Readers at a time.
const MOST: usize = 4;

/// Sends every reader at `address` a line of JSON per resource and then an empty one, each second.
pub fn stream(operator: Operator, address: SocketAddr) -> io::Result<()> {
    if !operator.is_developer() {
        return Err(io::Error::other("this is no developer's server"));
    }
    let listener = TcpListener::bind(address)?;
    listener.set_nonblocking(true)?;
    tracing::info!(address = %listener.local_addr()?, "resmon streams");
    let thread = thread::Builder::new().name("sixm-resmon".to_owned());
    thread.spawn(move || {
        let mut readers = Vec::new();
        // The folders are gone when the resources are.
        while operator.folders().is_some() {
            while let Ok((reader, _)) = listener.accept() {
                if readers.len() < MOST && prepare(&reader).is_ok() {
                    readers.push(reader);
                }
            }
            if !readers.is_empty()
                && let Ok(Some(look)) = operator.ask(Ask::Profile(Form::Json))
            {
                let look = look + "\n";
                readers.retain_mut(|reader| reader.write_all(look.as_bytes()).is_ok());
            }
            thread::sleep(EVERY);
        }
    })?;
    Ok(())
}

/// Some systems hand down that the listener does not wait.
fn prepare(reader: &TcpStream) -> io::Result<()> {
    reader.set_nonblocking(false)?;
    reader.set_write_timeout(Some(PATIENCE))
}
