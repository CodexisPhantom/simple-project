//! The sessions with the server of the launch, which every layer has: its frames, its greeting and
//! what the status file says about them.

use std::io;
use std::path::PathBuf;
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};

use sixm_client_core::visit::News;
use sixm_client_core::{Joins, Play, play};
use sixm_common::Role;
use sixm_game_api::{Game, ModelKey};
use sixm_net::BuildId;
use sixm_net::identity::ServerAddress;
use sixm_proto::{Hello, PINNED_BITCODE_WIRE, PROTOCOL};
use sixm_telemetry::SystemClock;
use sixm_telemetry::metrics::Registry;
use sixm_telemetry::paths::data_dir;

use crate::launch::{self, Launch, Report};
use crate::status::{ClientError, ServerState};
use crate::work::FrameHook;

/// The network's side of the frames of the game, once there are some.
static JOINS: OnceLock<Joins> = OnceLock::new();

/// The [`MakeFrameHook`](crate::work::MakeFrameHook) that plays the sessions with the server in the
/// frames of the game.
pub fn client_frame(
    registry: &Registry,
    game: Arc<dyn Game>,
    models: Vec<ModelKey>,
) -> Option<FrameHook> {
    client_frame_with(registry, game, models, |_, _| {})
}

/// The same, for a client that adds something of its own first: `prepare` gets the data folder too.
pub fn client_frame_with(
    registry: &Registry,
    game: Arc<dyn Game>,
    models: Vec<ModelKey>,
    prepare: impl FnOnce(&mut Play, PathBuf),
) -> Option<FrameHook> {
    let root = data_dir(Role::Client);
    let (joins, mut play) = play(Arc::new(SystemClock), registry, game, models, root.clone())
        .inspect_err(|error| tracing::error!(%error, "the client does not play"))
        .ok()?;
    JOINS.set(joins).ok()?;
    prepare(&mut play, root);
    Some(Box::new(move || play.frame()))
}

/// Joins the server of `launch` on a thread of its own, and plays there. `visit` is what reaches the
/// server: it gets the greeting for every attempt, and returns when there is nothing more to try.
/// `None` when there is no such thread: the status file says why.
pub fn join<V>(launch: Launch, visit: V) -> Option<JoinHandle<()>>
where
    V: FnOnce(
            &ServerAddress,
            &mut dyn FnMut() -> Option<Hello>,
            &Joins,
            &mut dyn FnMut(News),
        ) -> io::Result<()>
        + Send
        + 'static,
{
    let report = launch.report.clone();
    let joining = move || {
        let report = launch.report.clone();
        if let Err(error) = run(launch, visit) {
            tracing::error!(%error, "cannot join the server");
            refused(&report, &error);
        }
    };
    let thread = thread::Builder::new().name("sixm-net".to_owned());
    thread
        .spawn(joining)
        .inspect_err(|error| refused(&report, error))
        .ok()
}

pub(crate) fn refused(report: &Report, error: &dyn std::fmt::Display) {
    let error = ClientError::new("not-connected", &error);
    report.server(ServerState::Refused, Some(error));
}

fn run<V>(launch: Launch, visit: V) -> Result<(), Box<dyn std::error::Error>>
where
    V: FnOnce(
        &ServerAddress,
        &mut dyn FnMut() -> Option<Hello>,
        &Joins,
        &mut dyn FnMut(News),
    ) -> io::Result<()>,
{
    let server = ServerAddress::new(&launch.host, launch.port).ok_or("not the name of a server")?;
    let build: BuildId = launch.build.parse()?;
    let Launch {
        mut pass,
        player,
        report,
        ..
    } = launch;
    let hello = Hello {
        protocol: PROTOCOL,
        bitcode: PINNED_BITCODE_WIRE,
        client_version: 0,
        game_build_timestamp: build.timestamp,
        game_build_hash: build.hash,
        dev_name: Some(player),
        ticket: None,
    };
    // A server reads the ticket if it looks at accounts, and the name of a guest.
    let mut next = || {
        let ticket = pass.ticket(launch::now())?;
        Some(Hello {
            ticket,
            ..hello.clone()
        })
    };
    let joins = JOINS.get().ok_or("the client has no tick of the game")?;
    visit(&server, &mut next, joins, &mut |news| {
        tracing::info!(?news, %server, "server");
        let (state, trouble) = match news {
            News::Connecting => (ServerState::Connecting, None),
            News::Connected => (ServerState::Connected, None),
            News::Refused(trouble) => (ServerState::Refused, Some(trouble)),
            News::Ended(trouble) => (ServerState::None, Some(trouble)),
        };
        let error = trouble.map(|trouble| ClientError {
            fingerprint: trouble.key.map(|key| key.to_string()),
            ..ClientError::new(trouble.code, &trouble.message)
        });
        report.server(state, error);
    })?;
    Ok(())
}
