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
//! `sixm-proto` for the default port, `sixm-security` for the admission gate, the identity key and
//! the client of the central services,
//! `sixm-resources` for the tables of `server.toml` about resources and their lifecycle, and
//! `sixm-scripting` for their scripts (apps -> core).
//!
//! # Entry points
//! `main`.

mod api;
mod args;
mod bans;
mod config;
mod info;
mod link;
mod listen;
mod listing;
mod recording;
mod reload;
mod resmon;
mod resources;
mod sim;
mod spawns;

use std::path::Path;
use std::process::ExitCode;
use std::sync::{Arc, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use sixm_common::{Config, Error, Role, Tick};
use sixm_net::record::{CaptureRole, RecordMetrics, Recording};
use sixm_net::{NetConfig, NetError, SessionRegistry};
use sixm_proto::PROTOCOL;
use sixm_proto::version::encode_version;
use sixm_security::listing::ServerStatus;
use sixm_security::services::{ListedServer, ServerInfo, ServicesClient};
use sixm_security::{Accounts, Bans, Gate, PublicKeySet, ServerIdentity};
use sixm_sync::{Creator, Environment, ModelList, Players};
use sixm_telemetry::metrics::{Registry, names};
use sixm_telemetry::{Console, SystemClock, console};
use sixm_world::{MAX_ENTITIES, World};

use crate::config::ServerSections;
use crate::listing::Listing;
use crate::sim::{Game, SimMetrics, SimThread};

/// The model of a player's ped in the `[models]` of the build data. Clients get 0 while it is not
/// measured.
const PLAYER_PED: &str = "player_ped";
/// The key players know the server by, beside the config.
const IDENTITY_FILE: &str = "server-identity.toml";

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

    let default_path = Config::default_path(Role::Server).with_file_name(config::FILE);
    let path = args.config.unwrap_or_else(|| default_path.clone());
    // Before the logging settings are read from it: an error of this one quotes no value.
    let (mut sections, server_config) = match config::load(&path) {
        Ok(read) => read,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };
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
    tracing::debug!(
        path = %path.display(),
        convars = server_config.convars.len(),
        resources = server_config.resources.len(),
        "server.toml read"
    );

    let services = match sections.services.client() {
        Ok(services) => services,
        Err(error) => {
            eprintln!("error: [services] base_url: {error}");
            return ExitCode::from(1);
        }
    };
    if services.is_none() {
        match sections.server.accounts {
            // Said in /info.json too, so that no launcher sends a ticket that nobody can check.
            Accounts::Optional => sections.server.accounts = Accounts::Off,
            Accounts::Required => tracing::warn!(
                "accounts are required, but [services] base_url is not set: nobody can join, because \
                 no account can be checked"
            ),
            Accounts::Off => {}
        }
    }
    let identity_path = path.with_file_name(IDENTITY_FILE);
    let identity = match ServerIdentity::load_or_create(&identity_path) {
        Ok(identity) => identity,
        Err(error) => {
            eprintln!("error: {}: {error}", identity_path.display());
            return ExitCode::from(1);
        }
    };
    let bans = match Bans::load(&path.with_file_name(bans::FILE)) {
        Ok(bans) => bans,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };
    let info = describe(&sections, &identity);
    if let Some(problem) = info.problem() {
        eprintln!("error: [server] {problem}");
        return ExitCode::from(1);
    }
    let (accounts, max_players) = (sections.server.accounts, sections.server.max_players);
    let gate = Gate::new(
        accounts,
        max_players,
        // None until the services say which are theirs.
        PublicKeySet::new(),
        *identity.public_key().as_bytes(),
    );
    let gate = gate.with_bans(bans.clone());
    tracing::info!(accounts = accounts.label(), max_players, "who may join");
    if usize::from(max_players) >= MAX_ENTITIES {
        tracing::warn!(
            max_players,
            MAX_ENTITIES,
            "more places than the world has room for: nobody can join once it is full"
        );
    }
    let folder = path.parent().unwrap_or(Path::new(""));
    let more = args.resource.as_deref();
    let resources = resources::resources(folder, server_config, more, bans.clone());
    let (mut resources, operator) = match resources {
        Ok(resources) => resources,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };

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
    net_config.capacity = max_players.into();
    let registry = Arc::new(Mutex::new(SessionRegistry::new(
        net_config.clone(),
        Box::new(gate.clone()),
        Box::new(gate.clone()),
        Arc::new(SystemClock),
    )));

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
    let (world, players, for_scripts) = match seeded_world(&path, &sections, &metrics) {
        Ok(seeded) => seeded,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };
    resources.api().create_with(for_scripts);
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
    let console = bans::commands(console, resources.api());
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

    let certificate = match listen::certificate(&identity) {
        Ok(certificate) => certificate,
        Err(error) => {
            eprintln!("error: {error}");
            return ExitCode::from(1);
        }
    };
    resources.vouch_with(identity.signing_key().clone());
    // Players who connect by address compare it once.
    let fingerprint = identity.public_key().fingerprint();
    println!("server fingerprint: sha256:{fingerprint}");

    let has_pages = resources.has_pages();
    let game = Game {
        world,
        environment,
        players,
        resources,
    };
    let listing = services.and_then(|services| {
        let status = status(&sections, settings.tick_hz);
        list(
            services,
            identity,
            &info,
            status,
            gate,
            Arc::clone(&registry),
        )
    });
    let info = sections.server.public_info.then_some((info, has_pages));
    let served = SimThread::spawn(game, sim_metrics, recorder.clone())
        .map_err(NetError::from)
        .and_then(|sim| {
            listen::run(
                (net_config, certificate),
                (sections.net.bind, sections.net.threads),
                registry,
                (settings, info),
                recorder,
                sim,
                &metrics,
            )
        });
    drop(listing);
    // What a script changed a moment ago.
    bans::save(&bans);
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

/// What the server says of itself, with nobody on it.
fn describe(sections: &ServerSections, identity: &ServerIdentity) -> ServerInfo {
    let server = &sections.server;
    let checked = sections.net.require_same_build;
    ServerInfo {
        name: server.name.clone(),
        description: server.description.clone(),
        region: server.region.clone(),
        tags: server.tags.clone(),
        players_online: 0,
        max_players: server.max_players,
        accounts: server.accounts,
        version: env!("CARGO_PKG_VERSION").to_owned(),
        protocol: encode_version(PROTOCOL),
        game_build: sections.net.game_build.clone().filter(|_| checked),
        server_key: URL_SAFE_NO_PAD.encode(identity.public_key().as_bytes()),
        // Filled in when somebody asks: it changes while the server runs.
        pages: None,
    }
}

/// Its row on the master list. `None` for an operator who does not want one.
fn status(sections: &ServerSections, tick_hz: u16) -> Option<ServerStatus> {
    let server = &sections.server;
    Some(ServerStatus {
        players_online: 0,
        max_players: server.max_players,
        accounts: server.accounts,
        tick_rate: u8::try_from(tick_hz).unwrap_or(u8::MAX),
        protocol_version: encode_version(PROTOCOL),
        address: server.address.clone()?,
        region: server.region.clone(),
        tags: server.tags.clone(),
    })
}

/// Puts the server on the master list if it has a row there, and follows the keys of the services
/// either way.
fn list(
    services: ServicesClient,
    identity: ServerIdentity,
    info: &ServerInfo,
    status: Option<ServerStatus>,
    gate: Gate,
    registry: Arc<Mutex<SessionRegistry>>,
) -> Option<Listing> {
    let Some(status) = status else {
        tracing::info!("not on the master list: [server] address is not set");
        if gate.accounts() != Accounts::Off
            && let Err(error) = listing::follow_keys(services, gate)
        {
            tracing::warn!(%error, "nothing follows the keys that sign join tickets");
        }
        return None;
    };
    let status = move || ServerStatus {
        players_online: listen::players_online(&registry),
        ..status.clone()
    };
    let more = serde_json::json!({ "description": info.description }).to_string();
    let server = ListedServer::new(services, identity, info.name.clone(), more);
    Listing::spawn(server, status, gate)
        .inspect_err(|error| tracing::error!(%error, "not on the master list"))
        .ok()
}

/// The world with the entities of the config in it, the rules for who joins it, and those for what
/// scripts make in it.
fn seeded_world(
    config: &Path,
    sections: &ServerSections,
    metrics: &Registry,
) -> Result<(World, Players, Creator), Box<dyn std::error::Error>> {
    let net = &sections.net;
    let file = net.build_data.as_ref().map(|it| config.with_file_name(it));
    let (models, seats) = spawns::load_models(file.as_deref())
        .and_then(|models| {
            let seats = file.as_deref().map(spawns::load_seats).transpose()?;
            Ok((models, seats.flatten()))
        })
        .map_err(|error| format!("[net] build_data: {error}"))?;
    let ped = models.iter().find(|(name, _)| name == PLAYER_PED);
    let mut players = net.players_config(ped.map_or(0, |(_, id)| *id));
    if let Some(offsets) = seats {
        players.ownership.seat_offsets = offsets;
    }
    let models = ModelList::new(models, net.allowed_models.as_deref());
    let denied = metrics.counter(names::SERVER_ENTITY_CREATE_DENIED_TOTAL)?;
    let spawned = metrics.counter(names::SERVER_ENTITIES_SPAWNED_TOTAL)?;
    let rules = |models| Creator::new(net.create_config(), models, denied, spawned);
    let for_scripts = rules(models.clone());
    let mut creator = rules(models);
    let mut world = World::new();
    spawns::seed(&mut world, &mut creator, &sections.spawns);
    let rejects = metrics.counter(names::SERVER_VALIDATION_REJECTS_TOTAL)?;
    Ok((world, Players::new(players, creator, rejects), for_scripts))
}
