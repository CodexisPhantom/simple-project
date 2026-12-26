//! An update server in memory, and what it takes to sign for it. The keys are made for the tests.
// Not every test needs all of it.
#![allow(dead_code)]

use std::collections::BTreeMap;
use std::io::{self, Cursor, Read, Write};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Barrier, Mutex};

use sixm_layers::manifest::{ManifestSignature, ReleaseKeyCert, TrustAnchor};
use sixm_layers::revocation::Revocations;
use sixm_layers::update::{Body, UpdateSource};
use sixm_layers::{Channel, FileDigest};
use sixm_security::{SigningKey, Validity};
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, ZipWriter};

/// A version of PengVIn's client, and its library, helper and `mod.toml`.
pub type Pengvin = (&'static str, [Vec<u8>; 3]);

/// The files of a server, by name.
#[derive(Default)]
pub struct Server {
    pub files: Mutex<BTreeMap<String, Vec<u8>>>,
    /// How many requests fail from now on.
    pub failures: AtomicU32,
    /// How many requests there were.
    pub requests: AtomicU32,
    /// What it says about the length of every file, instead of the truth.
    pub length: Mutex<Option<Option<u64>>>,
    /// Stops the reading of the client or the bundle after its first piece: the reader waits here twice.
    pub halt: Mutex<Option<Arc<Barrier>>>,
    /// Lines for the table `launcher` of the next manifest.
    pub launcher: Mutex<Option<String>>,
    /// The version and the library, helper and `mod.toml` of PengVIn's client in the next manifest.
    pub pengvin: Mutex<Option<Pengvin>>,
}

impl Server {
    /// With the client, the bundle, and a manifest about them that is signed.
    pub fn offering(sequence: u64, client: (&str, &[u8]), cef: Option<(&str, &[u8])>) -> Self {
        let server = Self::default();
        server.offer(sequence, client, cef);
        server
    }

    pub fn offer(&self, sequence: u64, client: (&str, &[u8]), cef: Option<(&str, &[u8])>) {
        let launcher = self.launcher.lock().expect("no panic").clone();
        let launcher = launcher.unwrap_or("min_version = \"0.1.0\"\n".to_owned());
        let mut manifest = format!(
            "schema = 1\nchannel = \"stable\"\nsequence = {sequence}\n\
             published = \"2026-01-01T00:00:00Z\"\nexpires_at = \"2999-01-01T00:00:00Z\"\n\
             [launcher]\n{launcher}"
        );
        for (table, item) in [("client", Some(client)), ("cef", cef)] {
            if let Some((version, bytes)) = item {
                let (digest, size) = (FileDigest::of(bytes), bytes.len());
                manifest += &format!(
                    "[{table}]\nversion = \"{version}\"\nfile = \"{table}-{version}.bin\"\n\
                     sha256 = \"{digest}\"\nsize = {size}\n"
                );
                self.put(&format!("{table}-{version}.bin"), bytes);
            }
        }
        if let Some((version, files)) = self.pengvin.lock().expect("no panic").clone() {
            manifest += &format!("[pengvin]\nversion = \"{version}\"\n");
            for (part, bytes) in ["library", "helper", "mod"].into_iter().zip(files) {
                let (digest, size) = (FileDigest::of(&bytes), bytes.len());
                manifest += &format!(
                    "[pengvin.{part}]\nfile = \"{part}-{version}.bin\"\n\
                     sha256 = \"{digest}\"\nsize = {size}\n"
                );
                self.put(&format!("{part}-{version}.bin"), &bytes);
            }
        }
        self.put("manifest.toml", manifest.as_bytes());
        let signature = sign(manifest.as_bytes()).to_text();
        self.put("manifest.toml.sig", signature.as_bytes());
    }

    pub fn put(&self, name: &str, bytes: &[u8]) {
        let mut files = self.files.lock().expect("no panic");
        files.insert(name.to_owned(), bytes.to_vec());
    }

    /// Takes back the key that signs its manifests, with a signature of `by`.
    pub fn revoke(&self, by: &SigningKey) {
        let list = Revocations {
            root: root().public_key().key_id(),
            keys: vec![*release().public_key().as_bytes()],
        }
        .to_bytes();
        let text = Revocations::to_text(&list, &by.sign(&list));
        self.put("revoked.sig", text.as_bytes());
    }

    pub fn remove(&self, name: &str) {
        self.files.lock().expect("no panic").remove(name);
    }

    pub fn fail(&self, times: u32) {
        self.failures.store(times, Ordering::Relaxed);
    }

    pub fn requests(&self) -> u32 {
        self.requests.load(Ordering::Relaxed)
    }
}

impl UpdateSource for Server {
    fn open(&self, _: Channel, name: &str) -> io::Result<Body> {
        self.requests.fetch_add(1, Ordering::Relaxed);
        let fails = |left: u32| left.checked_sub(1);
        if (self.failures)
            .fetch_update(Ordering::Relaxed, Ordering::Relaxed, fails)
            .is_ok()
        {
            return Err(io::Error::other("no route to the server"));
        }
        let files = self.files.lock().expect("no panic");
        let bytes = files.get(name).ok_or(io::ErrorKind::NotFound)?.clone();
        let truth = Some(bytes.len() as u64);
        let length = *self.length.lock().expect("no panic");
        let halt = self.halt.lock().expect("no panic").clone();
        let halt = halt.filter(|_| name.starts_with("client-") || name.starts_with("cef-"));
        Ok(Body {
            length: length.unwrap_or(truth),
            reader: Box::new(Halted(Cursor::new(bytes), halt)),
        })
    }
}

/// A file of the server that may stop on the way.
struct Halted(Cursor<Vec<u8>>, Option<Arc<Barrier>>);

impl Read for Halted {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        if self.0.position() > 0
            && let Some(halt) = self.1.take()
        {
            halt.wait();
            halt.wait();
        }
        self.0.read(buffer)
    }
}

pub fn root() -> SigningKey {
    SigningKey::from_seed(&[1; 32])
}

pub fn release() -> SigningKey {
    SigningKey::from_seed(&[2; 32])
}

/// The root key that signs for the server.
pub fn anchor() -> TrustAnchor {
    TrustAnchor {
        key: *root().public_key().as_bytes(),
        retires_after: None,
    }
}

fn sign(manifest: &[u8]) -> ManifestSignature {
    let release = release();
    let certificate = ReleaseKeyCert {
        root: root().public_key().key_id(),
        key: *release.public_key().as_bytes(),
        // Until the year 3000.
        validity: Validity {
            issued_at: 1,
            expires_at: 32_503_680_000,
        },
    };
    ManifestSignature {
        certificate,
        by_root: root().sign(&certificate.to_bytes()),
        by_release_key: release.sign(manifest),
    }
}

/// An archive with these files. A name that starts with `->` is a link.
pub fn archive(files: &[(&str, &[u8])]) -> Vec<u8> {
    archive_with(CompressionMethod::DEFLATE, files)
}

pub fn archive_with(method: CompressionMethod, files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(method);
    for (name, bytes) in files {
        if let Some(link) = name.strip_prefix("->") {
            zip.add_symlink(link, "elsewhere", options).expect("a link");
        } else if name.ends_with('/') {
            zip.add_directory(*name, options).expect("a folder");
        } else {
            zip.start_file(*name, options).expect("a file");
            zip.write_all(bytes).expect("its bytes");
        }
    }
    zip.finish().expect("an archive").into_inner()
}
