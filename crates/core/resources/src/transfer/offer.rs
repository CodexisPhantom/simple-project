//! The side of the server: what every client may have, and the files one client asked for.

use std::collections::BTreeMap;
use std::fs::File;
use std::io::{Read as _, Seek as _, SeekFrom};
use std::sync::Arc;
use std::time::Duration;

use camino::{Utf8Path, Utf8PathBuf};
use sixm_net::ConnectionLike;
use sixm_proto::limits::MAX_CONTROL_FRAME;
use sixm_proto::{CapKind, ControlMessage, ResourceFileHeader, ResourceWant, TransferFailReason};
use sixm_security::SigningKey;
use sixm_security::capability::CapabilitySet;
use thiserror::Error;
use tokio::sync::{Mutex, mpsc};
use tokio::task::JoinSet;
use tokio::time::timeout;

use super::{Advert, CHUNK_BYTES, MAX_FILE_STREAMS, Reason};
use crate::config::Config;
use crate::manifest::ResourceName;
use crate::package::ResourcePackage;
use crate::package::digest::{self, Digest, MANIFEST_ENTRY_PATH, hex_encode};
use crate::store::Installed;
use crate::trust::TrustPolicy;
use crate::trust::client::statement;

/// How often a client may ask for one file: once, and once more when the stream was cut.
const MOST_REQUESTS: u8 = 2;

/// The packages that clients of a server get, which are those of the resources that run.
#[derive(Debug, Default)]
pub struct Offer {
    /// In the order the resources started, so that each comes after all it depends on.
    packages: Vec<Arc<Offered>>,
}

#[derive(Debug)]
struct Offered {
    advert: Advert,
    pages: Vec<ControlMessage>,
    package: Arc<ResourcePackage>,
}

/// A resource that runs on the server and that clients do without.
#[derive(Debug, Error)]
#[error("clients do not get `{resource}`: {why}")]
pub struct NotOffered {
    /// The resource.
    pub resource: ResourceName,
    /// What is in the way.
    pub why: String,
}

impl Offer {
    /// Offers the client side of `running`, which are packages in the order they started, each with
    /// what its client scripts may do. A package without a client side is left out.
    ///
    /// `identity` is the key of the server's certificate. With it the server vouches for the
    /// publishers in `trust`. What needs one of `refused` is refused too.
    pub fn new(
        running: impl IntoIterator<Item = (Installed, CapabilitySet)>,
        mut refused: Vec<NotOffered>,
        trust: &TrustPolicy,
        identity: Option<&SigningKey>,
        config: &Config,
    ) -> (Self, Vec<NotOffered>) {
        let mut offer = Self::default();
        let mut total: u64 = 0;
        for (installed, capabilities) in running {
            let Installed { package, signature } = installed;
            let manifest = &package.manifest;
            if manifest.client_paths().is_empty() {
                continue;
            }
            let mut dependencies = manifest.dependencies.iter().map(|it| &it.name);
            let lost = dependencies.find(|name| refused.iter().any(|it| it.resource == **name));
            let offered = match lost {
                Some(name) => Err(format!("it needs `{name}`, which they do not get")),
                None => Advert::new(&package, signature.as_ref(), capabilities)
                    .map_err(|error| error.to_string()),
            };
            let offered = offered.and_then(|mut advert| {
                // What comes after one that is too large may still fit.
                let with_it = total.saturating_add(advert.size());
                if with_it > config.max_server_bytes {
                    return Err(Reason::OverCap(CapKind::ServerTotal).to_string());
                }
                let publisher = signature.and_then(|it| trust.publisher(it.key_id));
                if let (Some(publisher), Some(identity)) = (publisher, identity) {
                    advert.statement = Some(statement(&advert, publisher, identity));
                }
                let pages = advert.pages().map_err(|error| error.to_string())?;
                total = with_it;
                Ok((advert, pages))
            });
            match offered {
                Ok((advert, pages)) => offer.packages.push(Arc::new(Offered {
                    advert,
                    pages,
                    package,
                })),
                Err(why) => refused.push(NotOffered {
                    resource: manifest.name.clone(),
                    why,
                }),
            }
        }
        (offer, refused)
    }

    /// What clients are told of each package.
    pub fn adverts(&self) -> impl Iterator<Item = &Advert> {
        self.packages.iter().map(|it| &it.advert)
    }
}

/// The files that one client gets. Dropping it ends the streams.
pub struct Uploads {
    /// The packages this client was told of and that are still offered.
    told: BTreeMap<Digest, Told>,
    queue: mpsc::UnboundedSender<Upload>,
    _workers: JoinSet<()>,
}

struct Told {
    offered: Arc<Offered>,
    /// How often each file was asked for.
    requests: BTreeMap<usize, u8>,
    has_failed: bool,
}

struct Upload {
    offered: Arc<Offered>,
    file: usize,
    from: u64,
}

impl Uploads {
    /// Nothing is sent yet. A stream that a client does not read for `stall` is given up.
    ///
    /// # Panics
    /// Outside of a tokio runtime, which does the sending.
    pub fn new<C: ConnectionLike>(conn: &C, stall: Duration) -> Self {
        let (queue, waiting) = mpsc::unbounded_channel();
        let waiting = Arc::new(Mutex::new(waiting));
        let mut workers = JoinSet::new();
        for _ in 0..MAX_FILE_STREAMS {
            workers.spawn(work(conn.clone(), Arc::clone(&waiting), stall));
        }
        Self {
            told: BTreeMap::new(),
            queue,
            _workers: workers,
        }
    }

    /// Takes what is offered now, and returns what the client has to be told of it. It hears of a
    /// package once.
    pub fn offer(&mut self, offer: &Offer) -> Vec<ControlMessage> {
        let is_offered = |digest: &Digest| offer.adverts().any(|it| it.digest == *digest);
        self.told.retain(|digest, _| is_offered(digest));
        let mut messages = Vec::new();
        for offered in &offer.packages {
            let digest = offered.advert.digest;
            self.told.entry(digest).or_insert_with(|| {
                messages.extend(offered.pages.iter().cloned());
                Told {
                    offered: Arc::clone(offered),
                    requests: BTreeMap::new(),
                    has_failed: false,
                }
            });
        }
        messages
    }

    /// Queues the files that a client asks for, and returns how many it cannot have.
    pub fn want(&mut self, wants: &[ResourceWant]) -> usize {
        let mut refused = 0;
        for want in wants {
            let mut told = self.told.get_mut(&want.package_digest);
            for file in &want.files {
                let found = told.as_mut().and_then(|told| {
                    let (index, entry) = told.offered.advert.file(&file.path)?;
                    let requests = told.requests.entry(index).or_default();
                    let is_right = file.have <= entry.size && *requests < MOST_REQUESTS;
                    is_right.then(|| {
                        *requests += 1;
                        Upload {
                            offered: Arc::clone(&told.offered),
                            file: index,
                            from: file.have,
                        }
                    })
                });
                match found {
                    // The workers live as long as this does.
                    Some(upload) => drop(self.queue.send(upload)),
                    None => refused += 1,
                }
            }
        }
        refused
    }

    /// Takes note that a client does without a package, and returns what to tell the operator:
    /// nothing when it was never told of that one, or said so before.
    pub fn failed(
        &mut self,
        digest: &Digest,
        file: Option<&str>,
        reason: &TransferFailReason,
    ) -> Option<String> {
        let told = self.told.get_mut(digest)?;
        if std::mem::replace(&mut told.has_failed, true) {
            return None;
        }
        let advert = &told.offered.advert;
        // Only names this server knows go into its log.
        let file = file.and_then(|path| advert.file(path));
        let file = file.map(|(_, entry)| format!("{}: ", entry.path));
        let why = match reason {
            TransferFailReason::HashMismatch { expected, actual } => {
                let (expected, actual) = (*expected, *actual);
                Reason::HashMismatch { expected, actual }.to_string()
            }
            TransferFailReason::OverCap(cap) => Reason::OverCap(*cap).to_string(),
            TransferFailReason::Truncated => Reason::Truncated.to_string(),
            TransferFailReason::SignatureFailed => "it does not trust the signature".to_owned(),
            TransferFailReason::Invalid => "it finds the package invalid".to_owned(),
            TransferFailReason::NotStored => "it could not store the package".to_owned(),
        };
        let digest = hex_encode(digest);
        Some(format!(
            "{} {} (sha256:{digest:.12}): {}{why}",
            advert.name,
            advert.version,
            file.unwrap_or_default()
        ))
    }
}

/// Sends one file after the other.
async fn work<C: ConnectionLike>(
    conn: C,
    waiting: Arc<Mutex<mpsc::UnboundedReceiver<Upload>>>,
    stall: Duration,
) {
    loop {
        let upload = waiting.lock().await.recv().await;
        let Some(upload) = upload else { return };
        if let Err(error) = send(&conn, &upload, stall).await {
            let advert = &upload.offered.advert;
            let path = &advert.files[upload.file].path;
            tracing::debug!(resource = %advert.name, %path, %error, "file not sent");
        }
    }
}

type Trouble = Box<dyn std::error::Error + Send + Sync>;

async fn send<C: ConnectionLike>(
    conn: &C,
    upload: &Upload,
    stall: Duration,
) -> Result<(), Trouble> {
    let advert = &upload.offered.advert;
    let entry = &advert.files[upload.file];
    let header = ResourceFileHeader {
        package_digest: advert.digest,
        path: entry.path.to_string(),
        size: entry.size,
        sha256: entry.sha256,
        offset: upload.from,
    };
    let mut stream = timeout(stall, conn.open_stream()).await??.unrecorded();
    timeout(stall, stream.write_frame(&header.frame()?)).await??;
    let path = entry.path.clone();
    let mut source = Source::open(Arc::clone(&upload.offered.package), path, upload.from)?;
    let mut left = entry.size - upload.from;
    while left > 0 {
        let (chunk, back) = tokio::task::spawn_blocking(move || {
            let chunk = source.next();
            (chunk, source)
        })
        .await?;
        source = back;
        let mut chunk = chunk?;
        // The file may have grown since.
        chunk.truncate(usize::try_from(left).unwrap_or(usize::MAX));
        if chunk.is_empty() {
            return Err("the file is shorter than it was".into());
        }
        for frame in chunk.chunks(MAX_CONTROL_FRAME) {
            timeout(stall, stream.write_frame(frame)).await??;
        }
        left -= chunk.len() as u64;
    }
    Ok(timeout(stall, stream.finish()).await??)
}

/// Where the bytes of a file come from. A change on the disk is for the client to find: it checks
/// the hash.
enum Source {
    Memory {
        package: Arc<ResourcePackage>,
        path: Utf8PathBuf,
        at: usize,
    },
    Disk(File),
}

impl Source {
    fn open(package: Arc<ResourcePackage>, path: Utf8PathBuf, from: u64) -> Result<Self, Trouble> {
        if in_memory(&package, &path).is_some() {
            let at = usize::try_from(from)?;
            return Ok(Self::Memory { package, path, at });
        }
        let (path, _) = digest::resolve_regular_file(package.root.path(), &path)?;
        let mut file = File::open(path)?;
        file.seek(SeekFrom::Start(from))?;
        Ok(Self::Disk(file))
    }

    /// The next bytes, none at the end.
    fn next(&mut self) -> std::io::Result<Vec<u8>> {
        match self {
            Self::Memory { package, path, at } => {
                let bytes = in_memory(package, path).and_then(|bytes| bytes.get(*at..));
                let bytes = bytes.unwrap_or_default();
                let chunk = &bytes[..bytes.len().min(CHUNK_BYTES)];
                *at += chunk.len();
                Ok(chunk.to_vec())
            }
            Self::Disk(file) => {
                let mut chunk = Vec::with_capacity(CHUNK_BYTES);
                file.take(CHUNK_BYTES as u64).read_to_end(&mut chunk)?;
                Ok(chunk)
            }
        }
    }
}

/// The contents of a file, if the package keeps them.
fn in_memory<'a>(package: &'a ResourcePackage, path: &Utf8Path) -> Option<&'a [u8]> {
    if path == MANIFEST_ENTRY_PATH {
        return Some(&package.manifest_raw);
    }
    package.contents.get(path).map(Vec::as_slice)
}
