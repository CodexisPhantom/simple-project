//! A small package on disk, for the tests of signatures and trust.
#![allow(dead_code, reason = "each test file uses its own part of this")]

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use sixm_resources::{PackageSignature, ResourcePackage, load_dir};
use sixm_security::SigningKey;

pub const SCRIPT: &str = "server/main.lua";

/// A package in its own folder, removed at the end of the test.
pub struct Fixture {
    root: PathBuf,
}

impl Fixture {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let root = std::env::temp_dir().join(format!(
            "sixm-signature-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        std::fs::create_dir_all(root.join("server")).unwrap();
        let fixture = Self { root };
        fixture.write(
            "resource.toml",
            "manifest_version = 1\nname = \"garage\"\nversion = \"1.2.0\"\n\
             server_scripts = [\"server/main.lua\"]\nfiles = [\"prices.json\"]\n",
        );
        fixture.write(SCRIPT, "print('hello')");
        fixture.write("prices.json", "{}");
        fixture
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    pub fn write(&self, path: &str, contents: &str) {
        std::fs::write(self.root.join(path), contents).unwrap();
    }

    /// Changes the lowest bit of the first byte of a file.
    pub fn flip_byte(&self, path: &str) {
        let path = self.root.join(path);
        let mut bytes = std::fs::read(&path).unwrap();
        bytes[0] ^= 1;
        std::fs::write(path, bytes).unwrap();
    }

    pub fn load(&self) -> ResourcePackage {
        load_dir(&self.root).unwrap()
    }

    /// Signs the package as it is now, and writes its `resource.sig`.
    pub fn sign(&self, key: &SigningKey) -> PackageSignature {
        let signature = PackageSignature::sign(&self.load(), key).unwrap();
        signature.write(&self.root).unwrap();
        signature
    }
}

impl Drop for Fixture {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

pub fn key(seed: u8) -> SigningKey {
    SigningKey::from_seed(&[seed; 32])
}
