//! What a Windows executable or DLL says about itself in its version resource.
//!
//! The file belongs to somebody else: a layer, or anything that lies in a mods folder. Nothing in it
//! is trusted: every offset is checked, and what makes no sense is no version resource.

use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::path::Path;

use semver::Version;

/// The headers of an image are in its first pages.
const MAX_HEADER: u64 = 64 * 1024;
/// Icons are the largest resources of a DLL.
const MAX_RESOURCES: u32 = 16 * 1024 * 1024;
/// The type of a version resource.
const RT_VERSION: u32 = 16;
/// Set in the offset of a resource entry that leads to another directory.
const IS_DIRECTORY: u32 = 1 << 31;

/// The product a file is a part of.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Product {
    /// Its name.
    pub name: String,
    /// Its version, when it is one of [semver](https://semver.org).
    pub version: Option<Version>,
}

/// The product that the version resource of the image at `path` names.
pub fn product(path: &Path) -> io::Result<Option<Product>> {
    let resources = resources(path)?;
    let block = resources.as_ref().and_then(Resources::version_block);
    Ok(block.and_then(product_in))
}

/// Whether the image at `path` has a version resource.
pub fn has_version_resource(path: &Path) -> io::Result<bool> {
    let resources = resources(path)?;
    Ok(resources.is_some_and(|it| it.entry(0, Some(RT_VERSION)).is_some()))
}

/// The resources of an image, from the root directory on.
struct Resources {
    bytes: Vec<u8>,
    /// Where they are once the image is loaded.
    address: u32,
}

impl Resources {
    /// Where the entry with this `id` leads, or the first one, of the directory at `directory`.
    fn entry(&self, directory: usize, id: Option<u32>) -> Option<u32> {
        let named = read_u16(&self.bytes, directory.checked_add(12)?)?;
        let numbered = read_u16(&self.bytes, directory.checked_add(14)?)?;
        let count = usize::from(named) + usize::from(numbered);
        let mut entries = (0..count).map_while(|index| {
            let entry = directory.checked_add(16 + index * 8)?;
            let leads_to = read_u32(&self.bytes, entry + 4)?;
            Some((read_u32(&self.bytes, entry)?, leads_to))
        });
        let found = entries.find(|(it, _)| id.is_none_or(|id| *it == id));
        found.map(|(_, leads_to)| leads_to)
    }

    /// The version resource: the first of them in the first language.
    fn version_block(&self) -> Option<&[u8]> {
        let mut leads_to = self.entry(0, Some(RT_VERSION))?;
        for _ in 0..2 {
            if leads_to & IS_DIRECTORY == 0 {
                return None;
            }
            leads_to = self.entry((leads_to & !IS_DIRECTORY) as usize, None)?;
        }
        if leads_to & IS_DIRECTORY != 0 {
            return None;
        }
        let data = leads_to as usize;
        let start = read_u32(&self.bytes, data)?.checked_sub(self.address)? as usize;
        let size = read_u32(&self.bytes, data.checked_add(4)?)? as usize;
        self.bytes.get(start..start.checked_add(size)?)
    }
}

/// Reads the resources of the image at `path`. `None` when it is no image or has none.
fn resources(path: &Path) -> io::Result<Option<Resources>> {
    let mut file = File::open(path)?;
    let mut header = Vec::new();
    file.by_ref().take(MAX_HEADER).read_to_end(&mut header)?;
    let Some((offset, address, size)) = locate_resources(&header) else {
        return Ok(None);
    };
    file.seek(SeekFrom::Start(offset))?;
    let mut bytes = Vec::new();
    let size = u64::from(size.min(MAX_RESOURCES));
    file.take(size).read_to_end(&mut bytes)?;
    Ok(Some(Resources { bytes, address }))
}

/// Where the resources are: in the file, in memory, and how many bytes.
fn locate_resources(header: &[u8]) -> Option<(u64, u32, u32)> {
    let signature = read_u32(header, 0x3c)? as usize;
    if header.get(signature..signature.checked_add(4)?)? != b"PE\0\0" {
        return None;
    }
    let coff = signature + 4;
    let sections = usize::from(read_u16(header, coff + 2)?);
    let optional_size = usize::from(read_u16(header, coff + 16)?);
    let optional = coff + 20;
    // The number of data directories, and the directories. The resources are the third one.
    let (count, directories) = match read_u16(header, optional)? {
        0x10b => (92, 96),
        0x20b => (108, 112),
        _ => return None,
    };
    if optional_size < directories + 3 * 8 || read_u32(header, optional + count)? < 3 {
        return None;
    }
    let address = read_u32(header, optional + directories + 2 * 8)?;
    let size = read_u32(header, optional + directories + 2 * 8 + 4)?;
    if address == 0 || size == 0 {
        return None;
    }
    let table = optional + optional_size;
    (0..sections).find_map(|index| {
        let section = table + index * 40;
        let virtual_size = read_u32(header, section + 8)?;
        let start = read_u32(header, section + 12)?;
        let raw_size = read_u32(header, section + 16)?;
        let raw_start = read_u32(header, section + 20)?;
        let inside = address.checked_sub(start)?;
        (inside < virtual_size.max(raw_size))
            .then(|| (u64::from(raw_start) + u64::from(inside), address, size))
    })
}

/// One block of a version resource. They are nested: version, table, language, text.
struct Block<'a> {
    key: String,
    value: &'a [u8],
    children: &'a [u8],
}

/// The blocks that follow each other in `bytes`.
fn blocks(mut bytes: &[u8]) -> impl Iterator<Item = Block<'_>> {
    std::iter::from_fn(move || {
        let length = usize::from(read_u16(bytes, 0)?);
        let whole = bytes.get(..length)?;
        let is_text = read_u16(whole, 4)? == 1;
        let (key, units) = text(whole.get(6..)?);
        let start = aligned(6 + (units + 1) * 2).min(length);
        // The length of a text is in characters.
        let size = usize::from(read_u16(whole, 2)?) << usize::from(is_text);
        let end = (start + size).min(length);
        bytes = bytes.get(aligned(length)..).unwrap_or_default();
        Some(Block {
            key,
            value: &whole[start..end],
            children: &whole[aligned(end).min(length)..],
        })
    })
}

fn product_in(version: &[u8]) -> Option<Product> {
    let version = blocks(version).next()?;
    let info = blocks(version.children).find(|it| it.key == "StringFileInfo")?;
    let texts = blocks(info.children).next()?.children;
    let named = |key: &str| {
        let value = blocks(texts).find(|it| it.key == key)?.value;
        Some(text(value).0)
    };
    Some(Product {
        name: named("ProductName")?,
        version: named("ProductVersion").and_then(|it| Version::parse(&it).ok()),
    })
}

/// The UTF-16 text at the start of `bytes`, up to a zero, and its length in units.
fn text(bytes: &[u8]) -> (String, usize) {
    let (units, _) = bytes.as_chunks();
    let units = units.iter().map(|unit| u16::from_le_bytes(*unit));
    let units: Vec<u16> = units.take_while(|unit| *unit != 0).collect();
    (String::from_utf16_lossy(&units), units.len())
}

fn aligned(offset: usize) -> usize {
    offset.next_multiple_of(4)
}

fn read_u16(bytes: &[u8], offset: usize) -> Option<u16> {
    let bytes = bytes.get(offset..offset.checked_add(2)?)?;
    Some(u16::from_le_bytes(bytes.try_into().ok()?))
}

fn read_u32(bytes: &[u8], offset: usize) -> Option<u32> {
    let bytes = bytes.get(offset..offset.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}
