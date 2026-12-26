//! The resources of the server on the simulation thread, and the operator's side of them.
//!
//! Packages are read on the thread that asks, so that no tick waits for a disk full of files. The
//! rest is the lifecycle of `sixm-resources` over the host of `sixm-scripting`.

use std::io;
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, RecvTimeoutError, SyncSender, TrySendError, sync_channel};
use std::sync::{Arc, Weak};
use std::time::Duration;

use sixm_common::{EntityId, SessionId};
use sixm_proto::{BagScope, BagValue, ControlMessage};
use sixm_resources::config::server_toml::Action;
use sixm_resources::{
    Change, Config, Installed, KvpLimits, KvpStore, Lifecycle, LifecycleError, Offer, Policy,
    Reload, ResourceName, ServerConfig, Store, TrustPolicy, Unusable,
};
use sixm_scripting::{
    Config as ScriptConfig, LuaHost, Outgoing, Received, ResourceProfile, profiler,
};
use sixm_security::ResourceMode;
use sixm_security::{Bans, EventId, ResourceId, SigningKey};
use sixm_telemetry::console::{Form, Session};
use sixm_telemetry::{Clock, Console, SystemClock};
use tokio::sync::watch;

use crate::api::Api;
use crate::link::{ClientLink, Ending};
use crate::reload::{Folders, Reloader};

/// What a coroutine that waits takes of the memory of its resource, about.
const WAITING_COROUTINE_BYTES: u64 = 2048;
/// Requests that may wait for the next tick.
const REQUESTS: usize = 16;
/// How long the operator waits for an answer. A tick is over long before.
const PATIENCE: Duration = Duration::from_secs(10);

/// Something for the simulation thread to do between two ticks.
pub(crate) enum Ask {
    /// Do this to a resource, with what is installed now.
    Act {
        action: Action,
        resource: ResourceName,
        force: bool,
        store: Store,
    },
    /// Start this resource again if `store` has a new version of it.
    Reload {
        resource: ResourceName,
        store: Store,
    },
    /// Say what each resource costs.
    Profile(Form),
    /// Say what this one costs, in a line.
    Cost(ResourceName),
    /// Run this line, if a resource has the command.
    Line(String),
}

struct Request {
    ask: Ask,
    /// Gets what to print, or `None` for a line nobody knows.
    answer: SyncSender<Option<String>>,
}

/// The resources, which only the simulation thread touches.
pub struct Resources {
    lifecycle: Lifecycle<LuaHost>,
    api: Api,
    /// What `server.toml` says to start, in order.
    boot: Vec<(Action, ResourceName)>,
    requests: Receiver<Request>,
    /// Where those that run are, for the watcher.
    folders: Arc<Folders>,
    config: Config,
    /// What clients get of those that run.
    offers: watch::Sender<Arc<Offer>>,
    /// Whether anything installed has a page, for `/info.json`.
    has_pages: Arc<AtomicBool>,
    /// The key of the server's certificate, to vouch for publishers.
    identity: Option<SigningKey>,
}

/// The side the console holds.
#[derive(Clone)]
pub struct Operator {
    config: Config,
    requests: SyncSender<Request>,
    folders: Weak<Folders>,
    mode: ResourceMode,
}

/// Reads the packages, and says which folders hold none.
fn installed(config: &Config) -> (Store, String) {
    let (store, unusable) = Store::read(config);
    let texts = unusable.iter().map(|Unusable { folder, error }| {
        tracing::warn!(folder = %folder.display(), %error, "no usable package");
        format!("{}: {error}\n", folder.display())
    });
    (store, texts.collect())
}

/// The resources of the server whose config is in `folder`. It is developer mode unless `server.toml`
/// says otherwise. `more` is a package that is elsewhere, and starts last.
pub fn resources(
    folder: &Path,
    mut server_config: ServerConfig,
    more: Option<&Path>,
    bans: Bans,
) -> Result<(Resources, Operator), String> {
    let mut config = Config::for_root(folder);
    if let Some(more) = more {
        let failed = |error| format!("--resource {}: {error}", more.display());
        let installed = Installed::read(more, &config).map_err(failed)?;
        let start = (Action::Ensure, installed.name().clone());
        server_config.resources.push(start);
        config.more_packages.push(more.to_owned());
    }
    let path = &config.trust_policy_path;
    let failed = |error: &dyn std::fmt::Display| format!("{}: {error}", path.display());
    let mut trust = match std::fs::read_to_string(path) {
        Ok(text) => TrustPolicy::parse(&text).map_err(|error| failed(&error))?,
        Err(error) if error.kind() == io::ErrorKind::NotFound => TrustPolicy::default(),
        Err(error) => return Err(failed(&error)),
    };
    for key in &server_config.trusted_keys {
        let trusted = trust.trust(key);
        trusted.map_err(|error| format!("server.toml: [trusted_keys]: {error}"))?;
    }
    let mode = match server_config.dev_mode {
        Some(false) => ResourceMode::Strict,
        Some(true) | None => ResourceMode::Developer,
    };
    if mode == ResourceMode::Developer {
        tracing::warn!(
            "developer mode: resources need no signature, and get most of what they declare"
        );
    }
    if server_config.aces.is_spoofable() {
        tracing::warn!(
            "server.toml: players choose their name on a server without accounts, so a right for \
             identifier:dev:<name> keeps nobody out who takes that name"
        );
    }
    config.keep_contents = mode == ResourceMode::Developer;
    let policy = Policy {
        mode,
        grants: server_config.grants,
        trust,
        limit_caps: server_config.limit_caps,
    };
    let caps = server_config.limit_caps;
    // A warning and no refusal: how many coroutines a resource may have is the operator's choice.
    if u64::from(caps.threads) * WAITING_COROUTINE_BYTES > u64::from(caps.memory_mb) << 20 {
        tracing::warn!(
            "server.toml: [resources] max_threads = {}: a waiting coroutine takes about 2 KB, so a resource \
             with {} MB runs out of memory before it has that many",
            caps.threads,
            caps.memory_mb
        );
    }
    let scripts = ScriptConfig {
        max_threads_server: caps.threads,
        dev_mode: mode == ResourceMode::Developer,
        ..ScriptConfig::default()
    };
    let kvp = KvpStore::open(
        &config.kvp_root,
        KvpLimits::default(),
        Arc::new(SystemClock),
    );
    let api = Api::new(
        kvp.map_err(|error| error.to_string())?,
        server_config.aces,
        bans,
        server_config.convars,
    );
    let host = LuaHost::server(scripts, Arc::new(SystemClock), Arc::new(api.clone()));
    let mut lifecycle = Lifecycle::new(host, policy);
    lifecycle.install(installed(&config).0);
    let (sender, requests) = sync_channel(REQUESTS);
    let folders = Arc::new(Folders::default());
    let operator = Operator {
        config: config.clone(),
        requests: sender,
        folders: Arc::downgrade(&folders),
        mode,
    };
    let resources = Resources {
        lifecycle,
        api,
        boot: server_config.resources,
        requests,
        folders,
        config,
        offers: watch::Sender::default(),
        has_pages: Arc::default(),
        identity: None,
    };
    resources.note_pages();
    Ok((resources, operator))
}

impl Resources {
    /// Vouches for the publishers of packages with the key of the server's certificate.
    pub fn vouch_with(&mut self, identity: SigningKey) {
        self.identity = Some(identity);
    }

    /// Whether anything installed has a page, now and later.
    pub fn has_pages(&self) -> Arc<AtomicBool> {
        Arc::clone(&self.has_pages)
    }

    fn note_pages(&self) {
        let has_pages = self.lifecycle.has_pages();
        self.has_pages.store(has_pages, Ordering::Relaxed);
    }

    /// What the scripts reach of the server, and the console too.
    pub fn api(&self) -> Api {
        self.api.clone()
    }

    /// What clients get, now and later.
    pub fn offers(&self) -> watch::Receiver<Arc<Offer>> {
        self.offers.subscribe()
    }

    /// Does what `server.toml` says. A resource that fails does not keep the others from starting.
    pub fn boot(&mut self) {
        for (action, resource) in std::mem::take(&mut self.boot) {
            let result = self.lifecycle.act(action, &resource);
            self.told(result);
        }
        self.sweep_entities();
    }

    /// A client is there, in routing bucket `bucket`.
    pub fn join(&mut self, client: &ClientLink, bucket: u16, ped: Option<EntityId>) {
        self.api.join(client, bucket, ped);
        self.lifecycle.backend().join(client.session);
        self.moved(client.session, bucket);
    }

    /// A client is in routing bucket `bucket` now.
    pub fn moved(&mut self, client: SessionId, bucket: u16) {
        self.lifecycle.backend().set_bucket(client, bucket);
    }

    /// Notes what `client` is told, for the state that goes with it.
    pub fn told_client(&mut self, client: SessionId, message: &ControlMessage) {
        let (entity, is_shown) = match message {
            ControlMessage::EntitySpawned { entity, .. } => (*entity, true),
            ControlMessage::EntityExit { entity } => (*entity, false),
            _ => return,
        };
        let entity = EntityId::from_bits(entity);
        self.lifecycle.backend().show(client, entity, is_shown);
    }

    /// Drops the state of entities that are gone.
    pub fn sweep_state(&mut self, is_live: impl Fn(EntityId) -> bool) {
        self.lifecycle.backend().sweep_state(is_live);
    }

    /// A client is gone.
    pub fn leave(&mut self, client: SessionId) {
        self.api.leave(client);
        self.lifecycle.backend().leave(client);
    }

    /// Hands a net event of a client to its handlers, which run in the next tick.
    pub fn receive(
        &mut self,
        client: SessionId,
        resource: u32,
        event: u32,
        payload: &[u8],
    ) -> Received {
        let host = self.lifecycle.backend();
        host.receive(client, ResourceId(resource), EventId(event), payload)
    }

    /// Takes one key of state that a client wrote. `simulates` says whether it simulates the entity.
    pub fn receive_state(
        &mut self,
        client: SessionId,
        bag: BagScope,
        key: &str,
        value: Option<BagValue>,
        simulates: bool,
    ) -> Received {
        let host = self.lifecycle.backend();
        host.receive_state(client, bag, key, value, simulates)
    }

    /// What the clients are told of the convars that changed since the last time.
    pub fn take_convars(&mut self) -> Vec<ControlMessage> {
        self.api.take_convars()
    }

    /// Who goes to which routing bucket since the last time.
    pub fn take_moves(&mut self) -> Vec<(SessionId, u16)> {
        self.api.take_moves()
    }

    /// What the scripts have for the clients since the last time.
    pub fn take_outgoing(&mut self) -> Vec<Outgoing> {
        self.lifecycle.backend().take_outgoing()
    }

    /// How many commands were refused to players since the last time.
    pub fn take_refused_commands(&mut self) -> u32 {
        self.lifecycle.backend().take_refused_commands()
    }

    /// The sessions that scripts want to end, since the last time.
    pub fn take_endings(&mut self) -> impl Iterator<Item = (SessionId, Ending)> {
        let kicks = self.api.take_kicks().into_iter();
        kicks.map(|(client, reason)| (client, Ending::Kicked(reason)))
    }

    /// One tick of all scripts, after what the operator asked for and before what they did. Returns
    /// the time they took.
    pub fn tick(&mut self) -> Duration {
        while let Ok(Request { ask, answer }) = self.requests.try_recv() {
            // Whoever does not wait any more knows it from the log.
            let _ = answer.try_send(self.answer(ask));
        }
        let report = self.lifecycle.backend().tick();
        self.lifecycle.sweep();
        for order in self.lifecycle.backend().take_orders() {
            let (by, resource) = (&order.by, &order.resource);
            tracing::info!(%by, %resource, action = ?order.action, "a script gives an order");
            let result = self.lifecycle.act(order.action, resource);
            self.told(result);
        }
        self.told(Ok(()));
        self.sweep_entities();
        report.cpu
    }

    fn sweep_entities(&self) {
        let lifecycle = &self.lifecycle;
        self.api.sweep_entities(|resource| lifecycle.runs(resource));
    }

    /// Stops all of them, in the reverse of the order they started in.
    pub fn stop(&mut self) {
        self.lifecycle.stop_all();
        self.told(Ok(()));
    }

    fn answer(&mut self, ask: Ask) -> Option<String> {
        match ask {
            Ask::Act {
                action,
                resource,
                force,
                store,
            } => {
                self.lifecycle.install(store);
                let result = match action {
                    Action::Stop => self.lifecycle.stop(&resource, force),
                    action => self.lifecycle.act(action, &resource),
                };
                Some(self.told(result))
            }
            Ask::Reload { resource, store } => {
                let clock = SystemClock;
                let started = clock.monotonic_us();
                let result = self.lifecycle.reload(&resource, store);
                self.told(Ok(()));
                let took = (clock.monotonic_us().0 - started.0) / 1000;
                let is_running = self.lifecycle.package(&resource).is_some();
                Some(match result {
                    // It stopped meanwhile.
                    Err(_) | Ok(Reload::Unchanged) => String::new(),
                    Ok(Reload::Done) => format!("{resource} reloaded in {took} ms"),
                    Ok(Reload::Partly(error)) => {
                        format!("{resource} reloaded in {took} ms, but not what needs it: {error}")
                    }
                    Ok(Reload::Failed(error)) if is_running => {
                        format!("reload of {resource} failed, previous version is running: {error}")
                    }
                    Ok(Reload::Failed(error)) => {
                        format!("reload of {resource} failed, and it does not run: {error}")
                    }
                })
            }
            Ask::Profile(form) => {
                let profiles = self.lifecycle.backend().profile();
                Some(match form {
                    Form::Table => profiler::table(&profiles),
                    Form::Json => {
                        let lines = profiles.iter().map(|it| it.json_line() + "\n");
                        lines.collect()
                    }
                })
            }
            Ask::Cost(resource) => {
                let profiles = self.lifecycle.backend().profile();
                let found = profiles.iter().find(|it| it.resource == resource.as_str());
                found.map(ResourceProfile::summary)
            }
            Ask::Line(line) => {
                let host = self.lifecycle.backend();
                let name = line.split_whitespace().next()?;
                if !host.commands().iter().any(|command| command.name == name) {
                    return None;
                }
                let ran = host.run_command(None, &line);
                Some(ran.err().map_or_else(String::new, |error| error.message))
            }
        }
    }

    /// Offers clients what runs now. Returns what they do without of the resources that started.
    fn offer(&mut self, changes: &[Change]) -> String {
        let (offer, refused) = self.lifecycle.offer(self.identity.as_ref(), &self.config);
        self.offers.send_replace(Arc::new(offer));
        let is_new = |name: &ResourceName| {
            let mut started = changes.iter().filter_map(|change| match change {
                Change::Started { resource, .. } => Some(resource),
                _ => None,
            });
            started.any(|it| it == name)
        };
        let refused = refused.iter().filter(|it| is_new(&it.resource));
        let refused = refused.map(|it| {
            tracing::warn!("{it}");
            format!("{it}\n")
        });
        refused.collect()
    }

    /// Logs what happened, and returns it for the operator.
    fn told(&mut self, result: Result<(), LifecycleError>) -> String {
        self.note_pages();
        let mut text = String::new();
        let changes = self.lifecycle.take_changes();
        if !changes.is_empty() {
            let running = self.lifecycle.running();
            self.folders.set(running.map(|it| &*it.package));
            text.push_str(&self.offer(&changes));
        }
        for change in changes {
            tracing::info!("{change}");
            text.push_str(&format!("{change}\n"));
        }
        if let Err(error) = result {
            tracing::error!("{error}");
            text.push_str(&format!("{error}\n"));
        }
        text
    }
}

impl Operator {
    /// What reloads resources whose files change, in developer mode only.
    pub fn reloader(&self) -> Option<Reloader> {
        self.is_developer().then(|| Reloader::new(self.clone()))
    }

    pub(crate) fn is_developer(&self) -> bool {
        self.mode == ResourceMode::Developer
    }

    pub(crate) fn config(&self) -> &Config {
        &self.config
    }

    /// Where the resources that run are, until the server stops.
    pub(crate) fn folders(&self) -> Option<Arc<Folders>> {
        self.folders.upgrade()
    }

    /// Adds `ensure`, `start`, `stop` and `restart`, and the commands of the resources.
    pub fn commands(self, console: Console) -> Console {
        let operator = Arc::new(self);
        let act = |action, takes_force: bool| {
            let operator = Arc::clone(&operator);
            move |words: &[&str], session: &mut Session<'_>| {
                let text = operator.act(action, takes_force, words);
                session.print(&text)
            }
        };
        let line = Arc::clone(&operator);
        console
            .command(
                "ensure",
                "<resource>: starts it if it does not run",
                act(Action::Ensure, false),
            )
            .command(
                "start",
                "<resource>: starts it, or restarts it",
                act(Action::Start, false),
            )
            .command(
                "stop",
                "<resource> [--force]: stops it, with --force also what needs it",
                act(Action::Stop, true),
            )
            .command(
                "restart",
                "<resource>: stops it and starts it again, with what needs it",
                act(Action::Restart, false),
            )
            .numbers("resmon", "what each resource costs; Enter ends watch", {
                let operator = Arc::clone(&operator);
                move |form| match operator.ask(Ask::Profile(form)) {
                    Ok(text) => text.unwrap_or_default(),
                    Err(why) => why,
                }
            })
            .otherwise(move |text, session| {
                match line.ask(Ask::Line(text.to_owned())) {
                    Ok(None) => return Ok(false),
                    Ok(Some(text)) if text.is_empty() => {}
                    Ok(Some(text)) | Err(text) => session.print(&text)?,
                }
                Ok(true)
            })
    }

    fn act(&self, action: Action, takes_force: bool, words: &[&str]) -> String {
        let (resource, force) = match words {
            [resource] => (resource, false),
            [resource, "--force"] | ["--force", resource] if takes_force => (resource, true),
            _ => return "expected the name of one resource".to_owned(),
        };
        let resource = match ResourceName::parse(resource) {
            Ok(resource) => resource,
            Err(error) => return error.to_string(),
        };
        let (store, unusable) = installed(&self.config);
        let ask = Ask::Act {
            action,
            resource,
            force,
            store,
        };
        match self.ask(ask) {
            Ok(text) => unusable + &text.unwrap_or_default(),
            Err(why) => why,
        }
    }

    pub(crate) fn ask(&self, ask: Ask) -> Result<Option<String>, String> {
        let (answer, answered) = sync_channel(1);
        let sent = self.requests.try_send(Request { ask, answer });
        sent.map_err(|error| match error {
            TrySendError::Full(_) => "the server is busy".to_owned(),
            TrySendError::Disconnected(_) => "the server is stopping".to_owned(),
        })?;
        answered
            .recv_timeout(PATIENCE)
            .map_err(|error| match error {
                RecvTimeoutError::Timeout => "no answer yet; the log will tell".to_owned(),
                RecvTimeoutError::Disconnected => "the server is stopping".to_owned(),
            })
    }
}
