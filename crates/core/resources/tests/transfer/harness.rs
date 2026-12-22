//! A server with packages, a player with a cache, and a QUIC connection between them.

use std::net::Ipv4Addr;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use sixm_net::{
    CertificateVerifier, Fingerprint, Listener, NetConfig, QuinnConnection, QuinnTransport,
    ServerIdentity, Transport,
};
use sixm_proto::{ControlMessage, TransferFailReason, alpn};
use sixm_resources::store::cache::Cache;
use sixm_resources::{
    Advert, ClientPackage, ClientTrust, Config, Digest, Failure, Fetched, Installed, NotOffered,
    Offer, Session, TrustPolicy, Uploads, fetch,
};
use sixm_security::admission::AdmissionMode;
use sixm_security::{CapabilitySet, SigningKey};
use sixm_telemetry::SystemClock;
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

/// Longer than anything takes that a test waits for.
const PATIENCE: Duration = Duration::from_secs(20);

/// A folder of a test, removed at its end.
pub struct Folder(PathBuf);

impl Folder {
    pub fn new(name: &str) -> Self {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let name = format!("sixm-transfer-{name}-{}-{number}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        std::fs::create_dir_all(&folder).expect("a folder");
        Self(folder)
    }

    pub fn path(&self) -> &Path {
        &self.0
    }

    pub fn write(&self, path: &str, contents: &str) {
        let path = self.0.join(path);
        std::fs::create_dir_all(path.parent().expect("a parent")).expect("a folder");
        std::fs::write(path, contents).expect("written");
    }

    /// Every file in it.
    pub fn files(&self) -> Vec<PathBuf> {
        let mut files = Vec::new();
        let mut folders = vec![self.0.clone()];
        while let Some(folder) = folders.pop() {
            for entry in std::fs::read_dir(folder).expect("readable") {
                let path = entry.expect("an entry").path();
                if path.is_dir() {
                    folders.push(path);
                } else {
                    files.push(path);
                }
            }
        }
        files
    }

    /// Whether a file in it has this text.
    pub fn contains(&self, text: &str) -> bool {
        let has = |path: &PathBuf| {
            let bytes = std::fs::read(path).expect("read");
            bytes.windows(text.len()).any(|it| it == text.as_bytes())
        };
        self.files().iter().any(has)
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The packages a server runs.
pub struct Server {
    pub folder: Folder,
    pub packages: Vec<Installed>,
    pub trust: TrustPolicy,
}

impl Server {
    pub fn new(name: &str) -> Self {
        Self {
            folder: Folder::new(&format!("{name}-server")),
            packages: Vec::new(),
            trust: TrustPolicy::default(),
        }
    }

    /// Writes a package, and has it run after the others.
    pub fn install(&mut self, name: &str, more: &str, files: &[(&str, &str)]) {
        let head = format!("manifest_version = 1\nname = \"{name}\"\nversion = \"1.0.0\"\n");
        self.folder
            .write(&format!("{name}/resource.toml"), &(head + more));
        for (path, contents) in files {
            self.folder.write(&format!("{name}/{path}"), contents);
        }
        let folder = self.folder.path().join(name);
        let installed = Installed::read(&folder, &Config::default());
        self.packages.push(installed.expect("a package"));
    }

    pub fn offer(&self) -> Offer {
        let (offer, refused) = self.offer_with(None, &Config::default());
        assert!(refused.is_empty(), "{refused:?}");
        offer
    }

    pub fn offer_with(
        &self,
        identity: Option<&SigningKey>,
        config: &Config,
    ) -> (Offer, Vec<NotOffered>) {
        let running = self.packages.iter().cloned();
        let running = running.map(|it| (it, CapabilitySet::default()));
        Offer::new(running, Vec::new(), &self.trust, identity, config)
    }
}

struct AnyCertificate;

impl CertificateVerifier for AnyCertificate {
    fn verify(&self, _: &[u8]) -> Result<(), String> {
        Ok(())
    }
}

/// A connection, seen from both ends.
pub struct Link {
    pub server: QuinnConnection,
    pub client: QuinnConnection,
    /// The key of the server's certificate.
    pub identity: SigningKey,
    _listener: Listener<QuinnConnection>,
    _transports: [QuinnTransport; 2],
}

impl Link {
    pub async fn new() -> Self {
        let key = rcgen::KeyPair::generate_for(&rcgen::PKCS_ED25519).expect("a key");
        let certificate = rcgen::CertificateParams::new(vec!["sixm".to_owned()])
            .and_then(|it| it.self_signed(&key))
            .expect("a certificate");
        // The seed is at a fixed place of the PKCS #8 form.
        let private = key.serialize_der();
        let identity = SigningKey::from_seed(private[16..48].try_into().expect("a seed"));
        assert_eq!(identity.public_key().as_bytes(), key.public_key_raw());

        let config = NetConfig::default();
        let certificate = ServerIdentity::from_der(certificate.der().to_vec(), private);
        let transport = QuinnTransport::server(config.clone(), certificate).expect("a server");
        let mut listener = transport
            .listen((Ipv4Addr::LOCALHOST, 0).into())
            .await
            .expect("bound");
        let client = QuinnTransport::client(config, Arc::new(AnyCertificate)).expect("a client");
        let address = listener.local_addr().expect("an address");
        let alpn = alpn();
        let (server, connected) = tokio::join!(listener.accept(), client.connect(address, alpn));
        Self {
            server: server.expect("accepted"),
            client: connected.expect("connected"),
            identity,
            _listener: listener,
            _transports: [transport, client],
        }
    }

    pub fn pinned(&self) -> Fingerprint {
        self.identity.public_key().fingerprint()
    }
}

/// Somebody who joins servers, with a cache that stays.
pub struct Player {
    pub folder: Folder,
    pub config: Config,
    pub trust: ClientTrust,
    sessions: AtomicU32,
}

/// What a player got in a session.
#[derive(Debug, Default)]
pub struct Joined {
    pub ready: Vec<ClientPackage>,
    pub failed: Vec<Failure>,
    /// What the server was told.
    pub told: Vec<ControlMessage>,
}

impl Joined {
    /// How many files were asked for.
    pub fn wanted(&self) -> usize {
        let wants = self.told.iter().filter_map(|it| match it {
            ControlMessage::ResourceWantList { wants } => Some(wants),
            _ => None,
        });
        wants.flatten().map(|want| want.files.len()).sum()
    }

    /// From which byte on the files were asked for.
    pub fn have(&self) -> Vec<u64> {
        let wants = self.told.iter().filter_map(|it| match it {
            ControlMessage::ResourceWantList { wants } => Some(wants),
            _ => None,
        });
        let files = wants.flatten().flat_map(|want| &want.files);
        files.map(|file| file.have).collect()
    }

    /// What the server was told of failures.
    pub fn failures(&self) -> impl Iterator<Item = (&Digest, Option<&str>, &TransferFailReason)> {
        self.told.iter().filter_map(|it| match it {
            ControlMessage::ResourceTransferFailed {
                digest,
                file,
                reason,
                ..
            } => Some((digest, file.as_deref(), reason)),
            _ => None,
        })
    }
}

/// The names of packages, sorted: which one is there first is up to the network.
pub fn names(packages: &[ClientPackage]) -> Vec<&str> {
    let names = packages.iter().map(|it| it.package.manifest.name.as_str());
    let mut names: Vec<_> = names.collect();
    names.sort_unstable();
    names
}

impl Player {
    pub fn new(name: &str) -> Self {
        let folder = Folder::new(&format!("{name}-player"));
        Self {
            config: Config::for_root(folder.path()),
            folder,
            trust: ClientTrust::default(),
            sessions: AtomicU32::new(0),
        }
    }

    pub fn cache(&self) -> Cache {
        Cache::open(&self.config, Arc::new(SystemClock)).expect("a cache")
    }

    /// The digests of the packages it has.
    pub fn cached(&self) -> Vec<Digest> {
        self.cache().packages().copied().collect()
    }

    pub fn has_error(&self) -> bool {
        self.folder.path().join("cache/last_error.json").exists()
    }

    /// What the launcher reads.
    pub fn error(&self) -> String {
        let path = self.folder.path().join("cache/last_error.json");
        std::fs::read_to_string(path).expect("an error")
    }

    pub fn session(&self, link: &Link, mode: AdmissionMode) -> Joining {
        let (adverts, heard) = mpsc::channel(64);
        let (out, fetched) = mpsc::channel(64);
        let session = Session {
            id: self.sessions.fetch_add(1, Ordering::Relaxed),
            server: link.pinned(),
            trust: self.trust.clone(),
            mode,
            config: self.config.clone(),
        };
        let cache = Arc::new(Mutex::new(self.cache()));
        let task = tokio::spawn(fetch(link.client.clone(), session, cache, heard, out));
        Joining {
            uploads: Uploads::new(&link.server, self.config.transfer_stall),
            adverts,
            fetched,
            task,
            joined: Joined::default(),
        }
    }

    /// Joins a server with this offer, and stays until each package runs or failed.
    pub async fn join(&self, offer: &Offer) -> Joined {
        self.join_over(&Link::new().await, offer, AdmissionMode::Offline)
            .await
    }

    pub async fn join_over(&self, link: &Link, offer: &Offer, mode: AdmissionMode) -> Joined {
        let mut session = self.session(link, mode);
        session.offer(offer).await;
        session.until(offer.adverts().count()).await;
        session.end().await
    }

    /// The same, where the server tells something else than it offers.
    pub async fn hear(&self, link: &Link, advert: &Advert, offer: &Offer) -> Joined {
        let mut session = self.session(link, AdmissionMode::Offline);
        session.uploads.offer(offer);
        session.tell(advert.pages().expect("pages")).await;
        session.until(1).await;
        session.end().await
    }
}

/// A session that goes on.
pub struct Joining {
    pub uploads: Uploads,
    adverts: mpsc::Sender<sixm_proto::AdvertisedResource>,
    fetched: mpsc::Receiver<Fetched>,
    task: JoinHandle<()>,
    pub joined: Joined,
}

impl Joining {
    pub async fn offer(&mut self, offer: &Offer) {
        let pages = self.uploads.offer(offer);
        self.tell(pages).await;
    }

    pub async fn tell(&mut self, pages: Vec<ControlMessage>) {
        for page in pages {
            let ControlMessage::ResourceAdvertisement(page) = page else {
                panic!("{page:?}");
            };
            self.adverts.send(*page).await.expect("it listens");
        }
    }

    /// The next thing that comes out. The server gets what is for it.
    pub async fn next(&mut self) {
        match self.hear().await {
            Fetched::Tell(message) => {
                if let ControlMessage::ResourceWantList { wants } = &message {
                    assert_eq!(self.uploads.want(wants), 0, "{wants:?}");
                }
                self.joined.told.push(message);
            }
            Fetched::Ready(package) => self.joined.ready.push(package),
            Fetched::Failed(failure) => self.joined.failed.push(failure),
        }
    }

    /// The next thing that comes out, which the server does not get.
    pub async fn hear(&mut self) -> Fetched {
        let next = tokio::time::timeout(PATIENCE, self.fetched.recv()).await;
        next.expect("something in time").expect("it goes on")
    }

    /// Waits until `count` packages are ready or failed.
    pub async fn until(&mut self, count: usize) {
        while self.joined.ready.len() + self.joined.failed.len() < count {
            self.next().await;
        }
    }

    pub async fn end(self) -> Joined {
        drop(self.adverts);
        let ended = tokio::time::timeout(PATIENCE, self.task).await;
        ended.expect("it ends in time").expect("no panic");
        self.joined
    }
}
