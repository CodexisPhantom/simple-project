//! `sixm resmon`: what each resource of a developer's server costs, once a second.

use std::io::{BufReader, ErrorKind, stdout};
use std::net::{SocketAddr, TcpStream};
use std::process::ExitCode;

use sixm_scripting::profiler;
use sixm_telemetry::console::Form;

use super::Done;

pub fn run(json: bool, server: SocketAddr) -> Done {
    let stream = TcpStream::connect(server)
        .map_err(|error| format!("no `sixm dev` streams at {server}: {error}"))?;
    let form = if json { Form::Json } else { Form::Table };
    match profiler::follow(BufReader::new(stream), form, stdout().lock()) {
        // Whoever reads this has seen enough, as `head` has.
        Err(error) if error.kind() == ErrorKind::BrokenPipe => Ok(ExitCode::SUCCESS),
        followed => Ok(followed.map(|()| ExitCode::SUCCESS)?),
    }
}
