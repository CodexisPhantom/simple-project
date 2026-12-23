//! SixM dedicated server: the process a server operator runs.
//!
//! # Owns
//! The server binary: argument and config parsing, wiring the server crates, running them.
//!
//! # Must not
//! Contain game-specific code (layering rule 5).
//! Hold logic worth a test; that lives in the core crates.
//!
//! # Depends on
//! `sixm-common` for config loading and logging setup, `sixm-telemetry` for
//! crash reporting, the clock, the metrics and the console, `sixm-net` for the
//! transport, the handshake and the session registry, `sixm-world` for the world
//! the simulation thread ticks, `sixm-sync` for its players and what may be created in it,
//! `sixm-proto` for the default port, `sixm-security` for the admission policy,
//! `sixm-resources` for `server.cfg` and the lifecycle of the resources, and
//! `sixm-scripting` for their scripts (apps -> core).
//!
//! # Entry points
//! `main`.

mod admission;
mod api;
mod args;
mod config;
mod link;
mod listen;
mod recording;
mod reload;
mod resmon;
mod resources;
mod server_cfg;
mod sim;
mod spawns;

use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use sixm_common::{Config, Error, Role, Tick};
use sixm_net::record::{CaptureRole, RecordMetrics, Recording};
use sixm_net::{NetConfig, NetError, SessionRegistry};
use sixm_sync::{Creator, Environment, ModelList, Players};
use sixm_telemetry::metrics::{Registry, names};
use sixm_telemetry::{Console, SystemClock, console};
use sixm_world::World;

use crate::config::ServerSections;
use crate::sim::{Game, SimMetrics, SimThread};

/// The model of a player's ped in the `[models]` of the build data. Clients get 0 while it is not
/// measured.
const PLAYER_PED: &str = "player_ped";

fn main() -> ExitCode {
    sixm_telemetry::crash::panic_hook::install(Role::Server);
    let args = match args::parse(std::env::args_os().skip(1)) {
        Ok(args) if args.help => {
            eprintln!("{}", args::USAGE);
            return ExitCode::SUCCESS;
        }
        Ok(args) => args,
        Err(error) => {
            eprintln!("error: {error}");
            eprintln!("{}", args::USAGE);
            return ExitCode::from(2);
        }
    };

    let default_path = Config::default_path(Role::Server);
    let path = args.config.unwrap_or_else(|| default_path.clone());
    let config = match Config::load(&path) {
        Ok(config) => config,
        Err(Error::ConfigNotFound { path: missing }) => {
            eprintln!(
                "warning: config {} not found; using defaults (role default {})",
                missing.display(),
                default_path.display()
            );
            Config::default().with_env_overrides()
        }
        Err(error) => {
            eprintln!("{error}");
            return ExitCode::from(1);
        }
    };

    let _guard = match sixm_common::logging::init(Role::Server, &config.log) {
        Ok(guard) => guard,
        Err(error) => {
            eprintln!("error: failed to initialise logging: {error}");
            return ExitCode::from(1);
        }
    };

    let sections = match ServerSections::load(&path) {
        Ok(sections) => sections,
        Err(Error::ConfigNotFound { .. }) => ServerSections::default(),
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };

    let server_cfg = match server_cfg::load(&path) {
        Ok(server_cfg) => server_cfg,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };

    // License file loading and verification arrive with M8-012/M8-004; until
    // then no verified certificate is available, so `auto` resolves to
    // developer mode.
    let certificate = None;
    let policy = match admission::build_policy(&sections.admission, &sections.net, certificate) {
        Ok(policy) => policy,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };
    admission::log_effective_capacity(&policy);
    let folder = path.parent().unwrap_or(Path::new(""));
    let more = args.resource.as_deref();
    let resources = resources::resources(folder, server_cfg, policy.mode(), more);
    let (mut resources, operator) = match resources {
        Ok(resources) => resources,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };

    let verifier = admission::build_verifier(&sections.admission);
    let settings = match sections.net.server_settings() {
        Ok(settings) => settings,
        Err(error) => {
            eprintln!("error: [net] game_build: {error}");
            return ExitCode::from(1);
        }
    };
    if sections.net.require_same_build && settings.build.is_none() {
        tracing::warn!("[net] game_build is not set: the game build of clients is not checked");
    }
    let environment = match sections.environment.config() {
        Ok(config) => Environment::new(config, Tick(0)),
        Err(error) => {
            eprintln!("error: [environment] {error}");
            return ExitCode::from(1);
        }
    };
    let mut net_config = NetConfig::from(&sections.net);
    if let Some(capacity) = policy.capacity() {
        net_config.capacity = usize::try_from(capacity).unwrap_or(usize::MAX);
    }
    let registry = Mutex::new(SessionRegistry::new(
        net_config.clone(),
        Box::new(verifier),
        Box::new(policy),
        Arc::new(SystemClock),
    ));

    let metrics = Registry::new();
    let registered = SimMetrics::register(&metrics)
        .and_then(|sim| Ok((sim, RecordMetrics::register(&metrics, CaptureRole::Server)?)));
    let (sim_metrics, record_metrics) = match registered {
        Ok(registered) => registered,
        Err(error) => {
            eprintln!("error: metrics: {error}");
            return ExitCode::from(1);
        }
    };
    let (world, players) = match seeded_world(&path, &sections, &metrics) {
        Ok(seeded) => seeded,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };
    if let Some(reloader) = operator.reloader()
        && let Err(error) = reloader.spawn()
    {
        tracing::warn!(%error, "resources do not reload when their files change");
    }
    if let Some(address) = args.resmon
        && let Err(error) = resmon::stream(operator.clone(), address)
    {
        tracing::warn!(%error, %address, "nothing streams what the resources cost");
    }
    let input = std::io::BufReader::new(std::io::stdin());
    let console = console::metrics(Console::default(), metrics.reader());
    let console = console::perf(console, metrics.reader());
    if let Err(error) = operator.commands(console).spawn(input, std::io::stdout()) {
        tracing::warn!(%error, "there is no console");
    }
    let recording = match args
        .record
        .map(|path| recording::start(&path, args.record_max_mb, &settings, record_metrics))
        .transpose()
    {
        Ok(recording) => recording,
        Err(error) => {
            eprintln!("error: cannot record: {error}");
            return ExitCode::from(1);
        }
    };
    let recorder = recording.as_ref().map(Recording::handle);

    let (certificate, key) = match listen::ephemeral_identity() {
        Ok(identity) => identity,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };
    resources.vouch_with(key);

    let game = Game {
        world,
        environment,
        players,
        resources,
    };
    let served = SimThread::spawn(game, sim_metrics, recorder.clone())
        .map_err(NetError::from)
        .and_then(|sim| {
            listen::run(
                (net_config, certificate),
                sections.net.bind,
                registry,
                settings,
                recorder,
                sim,
                &metrics,
            )
        });
    if let Some(recording) = recording {
        recording::finish(recording);
    }
    match served {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            tracing::error!(%error, "server stopped");
            eprintln!("error: {error}");
            ExitCode::from(1)
        }
    }
}

/// The world with the entities of the config in it, and the rules for who joins it.
fn seeded_world(
    config: &Path,
    sections: &ServerSections,
    metrics: &Registry,
) -> Result<(World, Players), Box<dyn std::error::Error>> {
    let net = &sections.net;
    let (models, seats) = match &net.build_data {
        Some(file) => {
            let file = config.with_file_name(file);
            spawns::load_models(&file)
                .and_then(|models| Ok((models, spawns::load_seats(&file)?)))
                .map_err(|error| format!("[net] build_data: {error}"))?
        }
        None => (Vec::new(), None),
    };
    let ped = models.iter().find(|(name, _)| name == PLAYER_PED);
    let mut players = net.players_config(ped.map_or(0, |(_, id)| *id));
    if let Some(offsets) = seats {
        players.ownership.seat_offsets = offsets;
    }
    let mut creator = Creator::new(
        net.create_config(),
        ModelList::new(models, net.allowed_models.as_deref()),
        metrics.counter(names::SERVER_ENTITY_CREATE_DENIED_TOTAL)?,
        metrics.counter(names::SERVER_ENTITIES_SPAWNED_TOTAL)?,
    );
    let mut world = World::new();
    spawns::seed(&mut world, &mut creator, &sections.spawns);
    let rejects = metrics.counter(names::SERVER_VALIDATION_REJECTS_TOTAL)?;
    Ok((world, Players::new(players, creator, rejects)))
}
