//! The network of the client of SixM, for a game process that has none of its own: PengVIn cuts the
//! game off, and starts this program beside the mod with the network (ADR-0042).
//!
//! # Owns
//! The process: its log, and the socket that is its input.
//!
//! # Must not
//! Hold anything else: what it does is `sixm_client_core::bridge`.
//!
//! # Entry points
//! `main`, started by the mod of PengVIn. It ends when the visit does, or when its game is gone.

#[cfg(unix)]
fn main() -> std::process::ExitCode {
    use std::os::fd::AsFd;
    use std::os::unix::net::UnixStream;
    use std::process::ExitCode;

    use sixm_common::{Config, Role, logging};

    let config = Config::load(Config::default_path(Role::Client))
        .unwrap_or_else(|_| Config::default().with_env_overrides());
    // Without a log it still does its work.
    let _log = logging::init(Role::Client, &config.log);
    // The same stream as the input, under a descriptor that is ours to own.
    let socket = std::io::stdin().as_fd().try_clone_to_owned();
    let ran = socket.map(UnixStream::from).and_then(|socket| {
        socket.set_nonblocking(true)?;
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()?;
        let served = runtime.block_on(async {
            let socket = tokio::net::UnixStream::from_std(socket)?;
            sixm_client_core::bridge::serve(socket).await
        });
        // A lookup of a name that still hangs must not keep a helper without a game.
        runtime.shutdown_background();
        served
    });
    match ran {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "the network helper of SixM stops");
            eprintln!("the network helper of SixM stops: {error}");
            ExitCode::FAILURE
        }
    }
}

#[cfg(not(unix))]
fn main() -> std::process::ExitCode {
    eprintln!("the network helper of SixM is only for PengVIn, on Linux");
    std::process::ExitCode::FAILURE
}
