//! Folders and DLLs for the tests.
// Not every test needs all of it.
#![allow(dead_code)]

use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

/// A folder that is removed at the end of the test.
pub struct Folder(pub PathBuf);

impl Folder {
    pub fn new() -> Self {
        static NEXT: AtomicU64 = AtomicU64::new(0);
        let id = NEXT.fetch_add(1, Ordering::Relaxed);
        let path = std::env::temp_dir().join(format!("sixm-layers-{}-{id}", std::process::id()));
        std::fs::create_dir_all(&path).expect("a folder");
        Self(path)
    }

    /// Writes a file, and the folders it is in.
    pub fn file(&self, name: &str, bytes: &[u8]) -> PathBuf {
        let path = self.0.join(name);
        std::fs::create_dir_all(path.parent().expect("a folder")).expect("folders");
        std::fs::write(&path, bytes).expect("written");
        path
    }
}

impl Drop for Folder {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Where the resources of an [`image`] are once it is loaded.
const ADDRESS: u32 = 0x1000;

/// A DLL of this product, as far as its version resource goes.
pub fn dll(product: &str, version: &str) -> Vec<u8> {
    let texts = [
        text("ProductName", product),
        text("ProductVersion", version),
    ];
    let table = block("040904b0", 1, &[], &texts.concat());
    let info = block("StringFileInfo", 1, &[], &table);
    let version = block("VS_VERSION_INFO", 0, &[0; 52], &info);
    // Type, name and language each have a directory with one entry. The last leads to the data.
    let mut resources = Vec::new();
    for (id, leads_to) in [(16, 24 | 1 << 31), (1, 48 | 1 << 31), (1033, 72_u32)] {
        resources.extend(directory(&[(id, leads_to)]));
    }
    for field in [ADDRESS + 88, version.len() as u32, 0, 0] {
        resources.extend(field.to_le_bytes());
    }
    resources.extend(version);
    image(&resources)
}

/// A directory of resources: what each number leads to.
pub fn directory(entries: &[(u32, u32)]) -> Vec<u8> {
    let mut bytes = vec![0; 14];
    bytes.extend((entries.len() as u16).to_le_bytes());
    for (id, leads_to) in entries {
        bytes.extend(id.to_le_bytes());
        bytes.extend(leads_to.to_le_bytes());
    }
    bytes
}

fn text(key: &str, value: &str) -> Vec<u8> {
    let value = value.encode_utf16().chain([0]);
    let value: Vec<u8> = value.flat_map(u16::to_le_bytes).collect();
    block(key, 1, &value, &[])
}

/// A block of a version resource, up to where the next one begins.
fn block(key: &str, kind: u16, value: &[u8], children: &[u8]) -> Vec<u8> {
    let units = if kind == 1 {
        value.len() / 2
    } else {
        value.len()
    };
    let mut bytes = vec![0; 2];
    bytes.extend((units as u16).to_le_bytes());
    bytes.extend(kind.to_le_bytes());
    bytes.extend(key.encode_utf16().chain([0]).flat_map(u16::to_le_bytes));
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes.extend(value);
    if !children.is_empty() {
        bytes.resize(bytes.len().next_multiple_of(4), 0);
        bytes.extend(children);
    }
    let length = bytes.len() as u16;
    bytes[..2].copy_from_slice(&length.to_le_bytes());
    bytes.resize(bytes.len().next_multiple_of(4), 0);
    bytes
}

/// An image that holds nothing but `resources`.
pub fn image(resources: &[u8]) -> Vec<u8> {
    const COFF: usize = 0x44;
    const OPTIONAL: usize = COFF + 20;
    const OPTIONAL_SIZE: usize = 0xf0;
    const SECTION: usize = OPTIONAL + OPTIONAL_SIZE;
    const RAW: usize = 0x200;
    let size = resources.len() as u32;
    let mut image = vec![0; RAW];
    let mut put = |at: usize, bytes: &[u8]| image[at..at + bytes.len()].copy_from_slice(bytes);
    put(0, b"MZ");
    put(0x3c, &0x40_u32.to_le_bytes());
    put(0x40, b"PE\0\0");
    put(COFF + 2, &1_u16.to_le_bytes());
    put(COFF + 16, &(OPTIONAL_SIZE as u16).to_le_bytes());
    put(OPTIONAL, &0x20b_u16.to_le_bytes());
    put(OPTIONAL + 108, &16_u32.to_le_bytes());
    put(OPTIONAL + 112 + 16, &ADDRESS.to_le_bytes());
    put(OPTIONAL + 112 + 20, &size.to_le_bytes());
    put(SECTION, b".rsrc");
    put(SECTION + 8, &size.to_le_bytes());
    put(SECTION + 12, &ADDRESS.to_le_bytes());
    put(SECTION + 16, &size.to_le_bytes());
    put(SECTION + 20, &(RAW as u32).to_le_bytes());
    image.extend(resources);
    image
}
