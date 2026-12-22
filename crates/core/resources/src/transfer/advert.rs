//! What a server says of one package, in pages that fit a control frame.

use semver::Version;
use sixm_proto::limits::MAX_CONTROL_FRAME;
use sixm_proto::{
    AdvertisedFile, AdvertisedResource, CapKind, ControlMessage, OperatorStatement, frame_control,
};
use sixm_security::capability::{Capability, CapabilitySet, Grant};
use sixm_security::{KeyId, SIGNATURE_LEN};

use super::{Failure, Reason};
use crate::config::Config;
use crate::error::{Error, Result};
use crate::manifest::ResourceName;
use crate::package::ResourcePackage;
use crate::package::digest::{self, Digest, Entry, MANIFEST_ENTRY_PATH};
use crate::signature::{PackageSignature, parse_key_id};

/// Bytes of a page for files and withheld hashes. The rest is for what every page repeats: two
/// names, the capabilities, a signature and a statement.
const PAGE_BYTES: usize = MAX_CONTROL_FRAME - 1024;
/// What a file takes besides its path: hash, size and lengths.
const FILE_BYTES: usize = 48;
/// More than any package within the caps needs.
const MAX_PARTS: u32 = 1024;

/// What a server says of one package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Advert {
    /// The resource.
    pub name: ResourceName,
    /// Its version.
    pub version: Version,
    /// The digest of the whole package, with the files the client does not get.
    pub digest: Digest,
    /// Who signed the digest.
    pub signed: Option<Signed>,
    /// The operator's word for that publisher.
    pub statement: Option<OperatorStatement>,
    /// What the operator lets its client scripts do.
    pub capabilities: CapabilitySet,
    /// The manifest and the client-side files, sorted by path.
    pub files: Vec<Entry>,
    /// The hash of the entry of every other file.
    pub withheld: Vec<Digest>,
}

/// The signature of a publisher over a package digest.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Signed {
    /// The key it was made with.
    pub key_id: KeyId,
    /// Ed25519 over the 32 bytes of the digest.
    pub signature: [u8; SIGNATURE_LEN],
}

impl Advert {
    /// What to say of `package` to a client that may do `capabilities` with it.
    pub fn new(
        package: &ResourcePackage,
        signature: Option<&PackageSignature>,
        capabilities: CapabilitySet,
    ) -> Result<Self> {
        let of_client = package.manifest.client_paths();
        let entries = digest::canonical_entry_list(&package.manifest_raw, &package.files)?;
        let (files, others): (Vec<_>, Vec<_>) = entries.into_iter().partition(|entry| {
            entry.path == MANIFEST_ENTRY_PATH || of_client.contains(entry.path.as_path())
        });
        digest::check_portable(files.iter().map(|entry| entry.path.as_str()))?;
        Ok(Self {
            name: package.manifest.name.clone(),
            version: package.manifest.version.clone(),
            digest: package.digest,
            signed: signature.map(|it| Signed {
                key_id: it.key_id,
                signature: it.signature,
            }),
            statement: None,
            capabilities,
            files,
            withheld: others.iter().map(digest::leaf).collect::<Result<_>>()?,
        })
    }

    /// The bytes a client without any of it has to get.
    pub fn size(&self) -> u64 {
        let sizes = self.files.iter().map(|entry| entry.size);
        sizes.fold(0, u64::saturating_add)
    }

    /// The control messages that say it. Each fits a frame, or it cannot be said.
    pub fn pages(&self) -> Result<Vec<ControlMessage>> {
        let mut pages = vec![self.empty_page()];
        let mut left = PAGE_BYTES;
        let mut room = |pages: &mut Vec<AdvertisedResource>, bytes: usize| {
            if bytes > left {
                pages.push(self.empty_page());
                left = PAGE_BYTES;
            }
            left = left.saturating_sub(bytes);
        };
        for file in &self.files {
            room(&mut pages, file.path.as_str().len() + FILE_BYTES);
            if let Some(page) = pages.last_mut() {
                page.files.push(AdvertisedFile {
                    path: file.path.to_string(),
                    size: file.size,
                    sha256: file.sha256,
                });
            }
        }
        for leaf in &self.withheld {
            room(&mut pages, leaf.len());
            if let Some(page) = pages.last_mut() {
                page.withheld.push(*leaf);
            }
        }
        let parts = pages.len() as u32;
        let mut frame = [0; MAX_CONTROL_FRAME];
        let numbered = (1..).zip(pages).map(|(part, page)| {
            let page = AdvertisedResource {
                part,
                parts,
                ..page
            };
            let message = ControlMessage::ResourceAdvertisement(Box::new(page));
            frame_control(&message, &mut frame).map_err(|error| Error::Manifest {
                key: "name, version or a path".to_owned(),
                reason: format!("clients cannot be told of it: {error}"),
            })?;
            Ok(message)
        });
        numbered.collect()
    }

    fn empty_page(&self) -> AdvertisedResource {
        AdvertisedResource {
            name: self.name.to_string(),
            version: self.version.to_string(),
            package_digest: self.digest,
            key_id: self.signed.map(|it| it.key_id.to_string()),
            signature: self.signed.map(|it| it.signature.to_vec()),
            capabilities: self.capabilities.iter().map(|it| it.to_string()).collect(),
            files: Vec::new(),
            part: 0,
            parts: 0,
            withheld: Vec::new(),
            statement: self.statement.clone(),
        }
    }

    /// The entry of a file, and its place.
    pub(crate) fn file(&self, path: &str) -> Option<(usize, &Entry)> {
        let mut files = self.files.iter().enumerate();
        files.find(|(_, entry)| entry.path == path)
    }

    pub(crate) fn failed(&self, file: Option<&str>, reason: Reason) -> Failure {
        Failure {
            resource: self.name.to_string(),
            digest: self.digest,
            file: file.map(str::to_owned),
            reason,
        }
    }

    /// Checks everything that can be known before a byte of the package moves: the caps, the paths,
    /// and that the files are those of the digest.
    fn check(&self, config: &Config) -> std::result::Result<(), Reason> {
        let invalid = |error: Error| Reason::Invalid(error.to_string());
        // The manifest comes on top of the files it names.
        if self.files.len() + self.withheld.len() > config.max_package_files + 1 {
            return Err(Reason::OverCap(CapKind::PackageFiles));
        }
        if self.files.iter().any(|it| it.size > config.max_file_bytes) {
            return Err(Reason::OverCap(CapKind::File));
        }
        if self.size() > config.max_package_bytes {
            return Err(Reason::OverCap(CapKind::PackageBytes));
        }
        match self.file(MANIFEST_ENTRY_PATH) {
            Some((_, entry)) if entry.size <= config.max_manifest_bytes as u64 => {}
            Some(_) => return Err(Reason::Invalid("its resource.toml is too large".to_owned())),
            None => return Err(Reason::Invalid("it has no resource.toml".to_owned())),
        }
        digest::check_portable(self.files.iter().map(|it| it.path.as_str())).map_err(invalid)?;
        let leaves = self.files.iter().map(digest::leaf);
        let mut leaves = leaves.collect::<Result<Vec<_>>>().map_err(invalid)?;
        leaves.extend(&self.withheld);
        if digest::digest_leaves(leaves) != self.digest {
            return Err(Reason::Invalid(
                "its files are not those of its digest".to_owned(),
            ));
        }
        Ok(())
    }
}

/// What came of a page.
#[derive(Debug, PartialEq, Eq)]
pub(crate) enum Page {
    /// More have to come.
    Part,
    /// This was the last one, and nothing is wrong with the whole.
    Whole(Box<Advert>),
    /// The package cannot be used.
    Refused(Failure),
    /// It cannot even be said of which resource it is.
    Nonsense,
}

/// Puts pages together. They come in order, one resource after the other, since the control stream
/// keeps the order.
#[derive(Debug, Default)]
pub(crate) struct Assembler {
    /// What there is of a resource, whose `part` is the last page that came.
    open: Option<AdvertisedResource>,
}

impl Assembler {
    pub(crate) fn add(&mut self, page: AdvertisedResource, config: &Config) -> Page {
        if ResourceName::parse(&page.name).is_err() {
            self.open = None;
            return Page::Nonsense;
        }
        let failed = |page: &AdvertisedResource, reason| {
            Page::Refused(Failure {
                resource: page.name.clone(),
                digest: page.package_digest,
                file: None,
                reason,
            })
        };
        let whole = match self.open.take() {
            None if page.part == 1 && page.parts <= MAX_PARTS => page,
            Some(open) if follows(&open, &page) => join(open, page),
            _ => {
                let why = "its advertisement is not in order".to_owned();
                return failed(&page, Reason::Invalid(why));
            }
        };
        // Nothing larger than a package may be is kept until the last page.
        if whole.files.len() + whole.withheld.len() > config.max_package_files + 1 {
            return failed(&whole, Reason::OverCap(CapKind::PackageFiles));
        }
        if whole.part < whole.parts {
            self.open = Some(whole);
            return Page::Part;
        }
        let refused = failed(&whole, Reason::Truncated);
        let checked = read(whole).and_then(|advert| {
            advert.check(config)?;
            Ok(advert)
        });
        match (checked, refused) {
            (Ok(advert), _) => Page::Whole(Box::new(advert)),
            (Err(reason), Page::Refused(failure)) => Page::Refused(Failure { reason, ..failure }),
            (Err(_), other) => other,
        }
    }
}

/// Whether `page` is the one after `open`, of the same advertisement.
fn follows(open: &AdvertisedResource, page: &AdvertisedResource) -> bool {
    open.part.checked_add(1) == Some(page.part)
        && open.parts == page.parts
        && open.name == page.name
        && open.version == page.version
        && open.package_digest == page.package_digest
        && open.key_id == page.key_id
        && open.signature == page.signature
        && open.capabilities == page.capabilities
        && open.statement == page.statement
}

fn join(mut open: AdvertisedResource, page: AdvertisedResource) -> AdvertisedResource {
    open.files.extend(page.files);
    open.withheld.extend(page.withheld);
    open.part = page.part;
    open
}

/// Reads the fields of a whole advertisement.
fn read(whole: AdvertisedResource) -> std::result::Result<Advert, Reason> {
    let invalid = |what: &str| Reason::Invalid(format!("its advertisement has a wrong {what}"));
    let signed = match (&whole.key_id, &whole.signature) {
        (None, None) => None,
        (Some(key_id), Some(signature)) => Some(Signed {
            key_id: parse_key_id(key_id).map_err(|_| invalid("key id"))?,
            signature: signature[..].try_into().map_err(|_| invalid("signature"))?,
        }),
        _ => return Err(invalid("signature")),
    };
    let capability = |name: &String| Capability::parse(name).map(Grant::Capability);
    let capabilities = whole.capabilities.iter().map(capability);
    let files = whole
        .files
        .iter()
        .map(|file| Entry::new(&file.path, file.sha256, file.size));
    let mut files = files
        .collect::<Result<Vec<_>>>()
        .map_err(|error| Reason::Invalid(error.to_string()))?;
    files.sort_by(|left, right| left.path.as_str().cmp(right.path.as_str()));
    Ok(Advert {
        name: ResourceName::parse(&whole.name).map_err(|_| invalid("name"))?,
        version: Version::parse(&whole.version).map_err(|_| invalid("version"))?,
        digest: whole.package_digest,
        signed,
        statement: whole.statement,
        capabilities: capabilities
            .collect::<std::result::Result<_, _>>()
            .map_err(|_| invalid("capability"))?,
        files,
        withheld: whole.withheld,
    })
}
