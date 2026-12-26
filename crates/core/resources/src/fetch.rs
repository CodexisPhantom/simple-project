//! Gets the packages of a server into the cache of a client, at join and whenever the server offers
//! another version (scripting.md §4.6).
//!
//! [`fetch`] is one task on the network runtime. The thread of the game only hands it the
//! advertisements and takes the packages that are ready, both over channels, so no frame waits for
//! a disk, a hash or the network.
//!
//! Nothing of a package runs before all of it was checked, in this order: the caps, the paths and
//! the digest of the advertisement, whoever vouches for it, the hash of every file, the manifest.

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, PoisonError};

use sixm_net::{ConnectionLike, Fingerprint, Stream};
use sixm_proto::{
    AdvertisedResource, CapKind, ControlMessage, ResourceFileHeader, TransferFailure,
};
use sixm_security::capability::{CapabilitySet, Grant};
use sixm_security::{KeyId, ResourceMode, Side};
use tokio::sync::mpsc;
use tokio::task::{JoinError, JoinSet};
use tokio::time::timeout;

use crate::config::Config;
use crate::error::Error;
use crate::manifest::{Manifest, ResourceName};
use crate::package::digest::{Digest, MANIFEST_ENTRY_PATH, hex_encode};
use crate::package::{PackageFile, PackageRoot, ResourcePackage, loader};
use crate::store::cache::{Cache, Prepared};
use crate::transfer::{Advert, Assembler, Failure, MAX_FILE_STREAMS, Page, Reason};
use crate::trust::{ClientTrust, Tier};

mod file;

use file::{Download, End, Missing, blocking, read_header, receive};

/// What a player brings to a server.
pub struct Session {
    /// The number the server gave this session.
    pub id: u32,
    /// The key of the server, as the player pinned it.
    pub server: Fingerprint,
    /// Whom the player trusts.
    pub trust: ClientTrust,
    /// Whether this is developer mode, which the player decides and not the server.
    pub mode: ResourceMode,
    /// The caps.
    pub config: Config,
}

/// What comes out of a transfer, in the order it happened.
#[derive(Debug)]
pub enum Fetched {
    /// The server has to be told this, on the control stream.
    Tell(ControlMessage),
    /// This package can start: all of it was checked, and all it depends on came before it.
    Ready(ClientPackage),
    /// This resource does without the player.
    Failed(Failure),
}

/// A package for the client's scripting host.
#[derive(Debug, Clone)]
pub struct ClientPackage {
    /// The client side of the package, in the cache.
    pub package: Arc<ResourcePackage>,
    /// What its scripts may do.
    pub capabilities: CapabilitySet,
    /// Who vouches for it.
    pub tier: Tier,
}

/// The files of a package, what its scripts may do, and who vouches for it, as one program says it
/// to another that has the same cache.
type Handover = (
    Digest,
    Vec<(String, u64, Digest)>,
    Vec<String>,
    (u8, [u8; 8]),
);

impl ClientPackage {
    /// For [`take_over`](Self::take_over), in the program that runs the package.
    pub fn handover(&self) -> Vec<u8> {
        let package = &self.package;
        let manifest = PackageFile::from_bytes(MANIFEST_ENTRY_PATH, &package.manifest_raw);
        let files = manifest.iter().chain(&package.files);
        let files = files.map(|it| (it.path.to_string(), it.size, it.sha256));
        let grants = self.capabilities.iter().map(|it| it.to_string());
        let tier = match self.tier {
            Tier::Server => (0, [0; 8]),
            Tier::Developer => (1, [0; 8]),
            Tier::Publisher(key) => (2, *key.as_bytes()),
            Tier::Operator(key) => (3, *key.as_bytes()),
        };
        let handover: Handover = (package.digest, files.collect(), grants.collect(), tier);
        // Numbers and texts: nothing that could fail.
        serde_json::to_vec(&handover).unwrap_or_default()
    }

    /// The package of `handover` from the cache of `config`. It is read from there as after its
    /// transfer: a file that is not as said, one the manifest does not name, and a right the
    /// manifest does not declare are refused.
    pub fn take_over(handover: &[u8], config: &Config) -> crate::error::Result<Self> {
        let invalid = |reason: String| Error::Manifest {
            key: "handover".to_owned(),
            reason,
        };
        let read: serde_json::Result<Handover> = serde_json::from_slice(handover);
        let (digest, files, grants, tier) = read.map_err(|error| invalid(error.to_string()))?;
        let tier = match tier {
            (0, _) => Tier::Server,
            (1, _) => Tier::Developer,
            (2, key) => Tier::Publisher(KeyId::from_bytes(key)),
            (3, key) => Tier::Operator(KeyId::from_bytes(key)),
            _ => return Err(invalid("an unknown kind of trust".to_owned())),
        };
        let entry = |(path, size, sha256): (String, u64, Digest)| PackageFile {
            path: path.into(),
            sha256,
            size,
        };
        let files: Vec<_> = files.into_iter().map(entry).collect();
        let folder = config.cache_root.join(hex_encode(&digest));
        let (root, manifest, manifest_raw, files) = loader::read_client(&folder, &files)?;
        let grants = grants.iter().map(|it| Grant::parse(it));
        let grants: std::result::Result<CapabilitySet, _> = grants.collect();
        let grants = grants.map_err(|error| invalid(error.to_string()))?;
        let capabilities = granted(&manifest, &grants).map_err(invalid)?;
        let package = ResourcePackage {
            manifest,
            root: PackageRoot::from_canonical(root),
            digest,
            files,
            manifest_raw,
            contents: BTreeMap::new(),
        };
        Ok(Self {
            package: Arc::new(package),
            capabilities,
            tier,
        })
    }
}

/// Gets the packages the server advertises, until `adverts` ends or the connection does.
///
/// What has arrived of a package stays in the cache for the next session on the server.
pub async fn fetch<C: ConnectionLike>(
    conn: C,
    session: Session,
    cache: Arc<Mutex<Cache>>,
    mut adverts: mpsc::Receiver<AdvertisedResource>,
    out: mpsc::Sender<Fetched>,
) {
    let mut run = Run {
        session,
        cache,
        out,
        assembler: Assembler::default(),
        resources: BTreeMap::new(),
        downloads: BTreeMap::new(),
        held: Vec::new(),
        jobs: JoinSet::new(),
        has_warned: false,
    };
    let id = run.session.id;
    run.with_cache(move |cache| cache.begin(id)).await;
    let stall = run.session.config.transfer_stall;
    loop {
        let is_waiting = !run.downloads.is_empty();
        let has_room = run.jobs.len() < MAX_FILE_STREAMS;
        let went_on = tokio::select! {
            page = adverts.recv() => match page {
                Some(page) => run.page(page).await,
                None => return,
            },
            Some(done) = run.jobs.join_next() => run.done(done).await,
            stream = conn.accept_stream(), if is_waiting && has_room => match stream {
                Ok(stream) => {
                    run.jobs.spawn(async move {
                        let header = timeout(stall, read_header(stream.unrecorded())).await;
                        Done::Header(header.ok().flatten())
                    });
                    Some(())
                }
                // The connection is over.
                Err(_) => return,
            },
            () = tokio::time::sleep(stall), if is_waiting && run.jobs.is_empty() => {
                run.stalled().await
            }
        };
        // Nobody listens any more.
        if went_on.is_none() {
            return;
        }
    }
}

/// The transfers of one session. Its functions return `None` when nobody listens any more.
struct Run {
    session: Session,
    cache: Arc<Mutex<Cache>>,
    out: mpsc::Sender<Fetched>,
    assembler: Assembler,
    /// The resources of the server, as they are now.
    resources: BTreeMap<ResourceName, Resource>,
    /// The packages of which files are missing.
    downloads: BTreeMap<Digest, Download>,
    /// Packages that wait for one they depend on.
    held: Vec<ClientPackage>,
    jobs: JoinSet<Done>,
    has_warned: bool,
}

struct Resource {
    digest: Digest,
    size: u64,
    state: State,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum State {
    Pending,
    Ready,
    Failed,
}

/// What a job of a stream ends with.
enum Done {
    Header(Option<(Stream, ResourceFileHeader)>),
    File {
        digest: Digest,
        file: usize,
        end: End,
    },
}

impl Run {
    async fn page(&mut self, page: AdvertisedResource) -> Option<()> {
        // A session hears of a package once.
        let is_known = |it: &Resource| it.digest == page.package_digest;
        if self.resources.values().any(is_known) {
            tracing::warn!(resource = ?page.name, "advertised twice");
            return Some(());
        }
        let advert = match self.assembler.add(page, &self.session.config) {
            Page::Part => return Some(()),
            Page::Nonsense => {
                tracing::warn!("the server advertises something without a proper name");
                return Some(());
            }
            Page::Refused(failure) => {
                if let Ok(name) = ResourceName::parse(&failure.resource) {
                    self.replace(name, failure.digest, 0).await;
                }
                return self.failed(failure).await;
            }
            Page::Whole(advert) => Arc::new(*advert),
        };
        let size = advert.size();
        self.replace(advert.name.clone(), advert.digest, size).await;
        let total = self.resources.values().map(|it| it.size);
        if total.fold(0, u64::saturating_add) > self.session.config.max_server_bytes {
            // The ones that came before it stay.
            if let Some(resource) = self.resources.get_mut(&advert.name) {
                resource.size = 0;
            }
            let reason = Reason::OverCap(CapKind::ServerTotal);
            return self.failed(advert.failed(None, reason)).await;
        }
        let Session {
            trust,
            server,
            mode,
            ..
        } = &self.session;
        let tier = match trust.check(&advert, *server, *mode) {
            Ok(tier) => tier,
            Err(why) => {
                let reason = Reason::Signature(why);
                return self.failed(advert.failed(None, reason)).await;
            }
        };
        let of_cache = Arc::clone(&advert);
        let prepared = self.with_cache(move |cache| cache.prepare(&of_cache)).await;
        match prepared {
            Ok(Prepared::Whole(package)) => self.whole(&advert, *package, tier).await,
            Ok(Prepared::Missing(files)) => {
                let missing = files.into_iter().map(|(file, have)| {
                    let missing = Missing {
                        have,
                        ..Missing::default()
                    };
                    (file, missing)
                });
                let download = Download {
                    advert: Arc::clone(&advert),
                    tier,
                    missing: missing.collect(),
                };
                let wants = download.wants(download.missing.keys().copied());
                self.downloads.insert(advert.digest, download);
                self.tell(wants).await
            }
            Err(error) => self.failed(advert.failed(None, reason(error))).await,
        }
    }

    /// Notes that this is the package of `name` now. An older one is not needed any more.
    async fn replace(&mut self, name: ResourceName, digest: Digest, size: u64) {
        let resource = Resource {
            digest,
            size,
            state: State::Pending,
        };
        self.held.retain(|it| it.package.manifest.name != name);
        let old = self.resources.insert(name, resource);
        if let Some(old) = old
            && self.drop_download(&old.digest)
        {
            self.discard(old.digest).await;
        }
    }

    async fn done(&mut self, done: Result<Done, JoinError>) -> Option<()> {
        match done {
            Ok(Done::Header(Some((stream, header)))) => self.receive(stream, header),
            // The files of a stream without a header are missed later.
            Ok(Done::Header(None)) => {}
            Ok(Done::File { digest, file, end }) => return self.ended(&digest, file, end).await,
            Err(error) if error.is_cancelled() => {}
            Err(error) => std::panic::resume_unwind(error.into_panic()),
        }
        Some(())
    }

    /// Starts to write a file, if it is one that was asked for.
    fn receive(&mut self, stream: Stream, header: ResourceFileHeader) {
        let digest = header.package_digest;
        let Some(download) = self.downloads.get_mut(&digest) else {
            return;
        };
        let Some((file, entry)) = download.advert.file(&header.path) else {
            return;
        };
        let is_it = (header.size, header.sha256) == (entry.size, entry.sha256);
        let left = entry.size.saturating_sub(header.offset);
        let missing = download.missing.get_mut(&file);
        let missing = missing.filter(|it| is_it && it.job.is_none() && it.have == header.offset);
        let Some(missing) = missing else {
            tracing::warn!(resource = %download.advert.name, "the server sends what nobody asked for");
            return;
        };
        let part = self
            .cache
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .part(&download.advert, file);
        let stall = self.session.config.transfer_stall;
        missing.job = Some(self.jobs.spawn(async move {
            let end = receive(stream, part, header.offset, left, stall).await;
            Done::File { digest, file, end }
        }));
    }

    async fn ended(&mut self, digest: &Digest, file: usize, end: End) -> Option<()> {
        let Some(download) = self.downloads.get_mut(digest) else {
            return Some(());
        };
        let advert = Arc::clone(&download.advert);
        let entry = &advert.files[file];
        let reason = match end {
            End::Whole => {
                download.missing.remove(&file);
                if !download.missing.is_empty() {
                    return Some(());
                }
                let tier = download.tier;
                self.downloads.remove(digest);
                let of_cache = Arc::clone(&advert);
                let promoted = self.with_cache(move |cache| cache.promote(&of_cache)).await;
                return match promoted {
                    Ok(package) => self.whole(&advert, package, tier).await,
                    Err(error) => self.failed(advert.failed(None, reason(error))).await,
                };
            }
            End::Cut => match self.ask_again(digest, [file]) {
                Some(wants) => return self.tell(wants).await,
                None => Reason::Truncated,
            },
            End::Wrong(actual) => Reason::HashMismatch {
                expected: entry.sha256,
                actual,
            },
            End::TooLong => Reason::Invalid("the server sends more than it announced".to_owned()),
            End::NotStored(error) => Reason::NotStored(error.to_string()),
        };
        let path = entry.path.as_str();
        self.failed(advert.failed(Some(path), reason)).await
    }

    /// Asks for the rest of files that were cut, or returns nothing if one was cut before.
    fn ask_again(
        &mut self,
        digest: &Digest,
        files: impl IntoIterator<Item = usize>,
    ) -> Option<Vec<ControlMessage>> {
        let download = self.downloads.get_mut(digest)?;
        let cache = self.cache.lock().unwrap_or_else(PoisonError::into_inner);
        let mut again = Vec::new();
        for file in files {
            let missing = download.missing.get_mut(&file)?;
            if std::mem::replace(&mut missing.was_cut, true) {
                return None;
            }
            missing.job = None;
            missing.have = cache.part(&download.advert, file).have();
            again.push(file);
        }
        Some(download.wants(again))
    }

    /// The server stopped sending although files are missing. They count as cut.
    async fn stalled(&mut self) -> Option<()> {
        let stalled: Vec<_> = self.downloads.keys().copied().collect();
        for digest in stalled {
            let Some(download) = self.downloads.get(&digest) else {
                continue;
            };
            let advert = Arc::clone(&download.advert);
            let files: Vec<_> = download.missing.keys().copied().collect();
            match self.ask_again(&digest, files) {
                Some(wants) => self.tell(wants).await?,
                None => self.failed(advert.failed(None, Reason::Truncated)).await?,
            }
        }
        Some(())
    }

    /// All of a package is there and was checked.
    async fn whole(&mut self, advert: &Advert, package: ResourcePackage, tier: Tier) -> Option<()> {
        let capabilities = match granted(&package.manifest, &advert.capabilities) {
            Ok(capabilities) => capabilities,
            Err(why) => return self.failed(advert.failed(None, Reason::Invalid(why))).await,
        };
        self.held.push(ClientPackage {
            package: Arc::new(package),
            capabilities,
            tier,
        });
        self.release().await
    }

    /// Lets the packages go whose dependencies are all there, and fails those that lost one. One the
    /// server never spoke of has nothing for clients: it speaks of dependencies first.
    async fn release(&mut self) -> Option<()> {
        loop {
            let resources = &self.resources;
            let state = |name: &ResourceName| resources.get(name).map(|it| it.state);
            let next = self.held.iter().enumerate().find_map(|(index, it)| {
                let needs = || it.package.manifest.dependencies.iter().map(|it| &it.name);
                let failed = needs().find(|name| state(name) == Some(State::Failed));
                let is_ready = needs().all(|name| state(name) != Some(State::Pending));
                (failed.is_some() || is_ready).then(|| (index, failed.cloned()))
            });
            let Some((index, failed)) = next else {
                return Some(());
            };
            let ready = self.held.remove(index);
            let ResourcePackage {
                manifest, digest, ..
            } = &*ready.package;
            let resource = self.resources.get_mut(&manifest.name);
            let resource = resource.filter(|it| it.digest == *digest);
            let Some(failed) = failed else {
                if let Some(resource) = resource {
                    resource.state = State::Ready;
                }
                self.log(&ready);
                self.out.send(Fetched::Ready(ready)).await.ok()?;
                continue;
            };
            if let Some(resource) = resource {
                resource.state = State::Failed;
            }
            // The package itself is fine, and stays in the cache.
            let failure = Failure {
                resource: manifest.name.to_string(),
                digest: *digest,
                file: None,
                reason: Reason::Dependency(failed.to_string()),
            };
            self.report(failure).await?;
        }
    }

    fn log(&mut self, ready: &ClientPackage) {
        let Manifest { name, version, .. } = &ready.package.manifest;
        let tier = ready.tier;
        if tier == Tier::Developer && !std::mem::replace(&mut self.has_warned, true) {
            tracing::warn!("developer mode: packages run without a signature anybody trusts");
        }
        tracing::info!(resource = %name, %version, %tier, "package ready");
    }

    /// Does without a package, and without all that needs it.
    async fn failed(&mut self, failure: Failure) -> Option<()> {
        let digest = failure.digest;
        self.drop_download(&digest);
        self.discard(digest).await;
        for resource in self.resources.values_mut() {
            if resource.digest == digest {
                resource.state = State::Failed;
            }
        }
        if let Some(reason) = failure.reason.wire() {
            let told = ControlMessage::ResourceTransferFailed(Box::new(TransferFailure {
                resource: failure.resource.clone(),
                digest,
                file: failure.file.clone(),
                reason,
            }));
            self.tell([told]).await?;
        }
        self.report(failure).await?;
        Box::pin(self.release()).await
    }

    async fn report(&mut self, failure: Failure) -> Option<()> {
        tracing::error!("{failure}");
        let noted = failure.clone();
        let noted = self.with_cache(move |cache| cache.note(&noted)).await;
        if let Err(error) = noted {
            tracing::warn!(%error, "the launcher will not know");
        }
        self.out.send(Fetched::Failed(failure)).await.ok()
    }

    async fn tell(&mut self, messages: impl IntoIterator<Item = ControlMessage>) -> Option<()> {
        for message in messages {
            self.out.send(Fetched::Tell(message)).await.ok()?;
        }
        Some(())
    }

    /// Stops the streams of a package, and says whether there was one to stop.
    fn drop_download(&mut self, digest: &Digest) -> bool {
        let Some(download) = self.downloads.remove(digest) else {
            return false;
        };
        let jobs = download.missing.into_values().filter_map(|it| it.job);
        jobs.for_each(|job| job.abort());
        true
    }

    async fn discard(&mut self, digest: Digest) {
        let discarded = self.with_cache(move |cache| cache.discard(&digest)).await;
        if let Err(error) = discarded {
            tracing::warn!(%error, "parts of a package are left in the cache");
        }
    }

    /// Does something with the cache, on a thread that may wait for the disk.
    async fn with_cache<T: Send + 'static>(
        &self,
        work: impl FnOnce(&mut Cache) -> T + Send + 'static,
    ) -> T {
        let cache = Arc::clone(&self.cache);
        let work = move || work(&mut cache.lock().unwrap_or_else(PoisonError::into_inner));
        blocking(work).await
    }
}

/// What the scripts of a package may do: what the operator grants, as far as the package declares
/// it. A server cannot give a published package more than its author asked for.
fn granted(manifest: &Manifest, operator: &CapabilitySet) -> Result<CapabilitySet, String> {
    let declared = manifest.declared(Side::Client);
    let excess = CapabilitySet::effective(operator, &declared);
    excess.map_err(|missing| {
        let names: Vec<_> = missing.0.iter().map(|it| it.to_string()).collect();
        format!(
            "the server grants what it does not declare: {}",
            names.join(", ")
        )
    })
}

fn reason(error: Error) -> Reason {
    match error {
        Error::Io(_) | Error::ReadFile { .. } => Reason::NotStored(error.to_string()),
        error => Reason::Invalid(error.to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_handover_is_taken_only_as_the_cache_has_it() {
        let name = format!("sixm-handover-{}", std::process::id());
        let root = std::env::temp_dir().join(name);
        let _ = std::fs::remove_dir_all(&root);
        let config = Config::for_root(&root);
        let digest = [7; 32];
        let folder = config.cache_root.join(hex_encode(&digest));
        std::fs::create_dir_all(&folder).expect("a folder");
        let manifest = "manifest_version = 1\nname = \"a\"\nversion = \"0.1.0\"\n\
                        client_scripts = [\"main.lua\"]\ncapabilities = [\"game.read\"]\n";
        let entry = |path: &str, text: &str| {
            std::fs::write(folder.join(path), text).expect("written");
            let file = PackageFile::from_bytes(path, text.as_bytes()).expect("a file");
            (path.to_owned(), file.size, file.sha256)
        };
        let files = vec![
            entry(MANIFEST_ENTRY_PATH, manifest),
            entry("main.lua", "print()"),
        ];
        let take = |files: &[(String, u64, Digest)], grant: &str| {
            let handover: Handover = (digest, files.to_vec(), vec![grant.to_owned()], (0, [0; 8]));
            let bytes = serde_json::to_vec(&handover).expect("json");
            (ClientPackage::take_over(&bytes, &config), bytes)
        };

        let (package, bytes) = take(&files, "game.read");
        assert_eq!(package.expect("as it is").handover(), bytes);
        let (more, _) = take(&files, "game.write");
        more.expect_err("a right the manifest does not declare");
        let mut outside = files.clone();
        outside[1].0 = "../main.lua".to_owned();
        take(&outside, "game.read")
            .0
            .expect_err("a path that leaves the folder");
        take(&files[..1], "game.read")
            .0
            .expect_err("a script that is not said");
        std::fs::write(folder.join("main.lua"), "os.exit()").expect("written");
        take(&files, "game.read")
            .0
            .expect_err("a file that changed");
        let _ = std::fs::remove_dir_all(&root);
    }
}
