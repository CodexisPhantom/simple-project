//! `cargo xtask debug-id <program> <pdb>`: the ID that joins a program of Windows to its PDB, made
//! from the program alone.
//!
//! The linker makes it from the PDB, and the PDB holds the path of a folder that the compiler names at
//! random. So two builds of one commit differed in the ID and in the time stamps, which are a hash
//! over it, and in nothing else. This writes a hash of the program without them into both files.

use std::fs;

use anyhow::{Context as _, Result, ensure};
use sha2::{Digest as _, Sha256};

const USAGE: &str = "usage: cargo xtask debug-id <program.exe or .dll> <program.pdb>";

pub(crate) fn run(args: &[String]) -> Result<()> {
    let [program, pdb] = args else {
        anyhow::bail!(USAGE);
    };
    let mut image = fs::read(program).with_context(|| program.clone())?;
    let mut symbols = fs::read(pdb).with_context(|| pdb.clone())?;
    pin(&mut image, &mut symbols).with_context(|| program.clone())?;
    fs::write(program, image).with_context(|| program.clone())?;
    fs::write(pdb, symbols).with_context(|| pdb.clone())
}

/// Replaces the ID and the time stamps of `image`, and the same in `symbols`, its PDB.
fn pin(image: &mut [u8], symbols: &mut [u8]) -> Result<()> {
    let (stamps, id) = places(image)?;
    let old = image[id..id + 16].to_vec();
    // The header of the PDB: version, time stamp, age, ID. The linker's ID is there and nowhere else.
    let mut found = symbols.windows(16).enumerate().filter(|(_, it)| *it == old);
    let (Some((in_symbols, _)), None) = (found.next(), found.next()) else {
        anyhow::bail!("this PDB is not the one of the program");
    };
    ensure!(in_symbols >= 8, "this PDB is not the one of the program");

    image[id..id + 16].fill(0);
    for &at in &stamps {
        image[at..at + 4].fill(0);
    }
    let hash = Sha256::digest(&*image);
    image[id..id + 16].copy_from_slice(&hash[..16]);
    for &at in &stamps {
        image[at..at + 4].copy_from_slice(&hash[16..20]);
    }
    symbols[in_symbols..in_symbols + 16].copy_from_slice(&hash[..16]);
    symbols[in_symbols - 8..in_symbols - 4].copy_from_slice(&hash[16..20]);
    Ok(())
}

/// Where the time stamps of a 64-bit program are, and where its ID is. All of them lie inside `image`.
fn places(image: &[u8]) -> Result<(Vec<usize>, usize)> {
    let bytes = |at: usize, len: usize| {
        at.checked_add(len)
            .and_then(|end| image.get(at..end))
            .context("the program is cut off")
    };
    let short = |at| Ok::<_, anyhow::Error>(u16::from_le_bytes(bytes(at, 2)?.try_into()?));
    let long = |at| Ok::<_, anyhow::Error>(u32::from_le_bytes(bytes(at, 4)?.try_into()?) as usize);

    let pe = long(0x3c)?;
    ensure!(
        bytes(pe, 4)? == b"PE\0\0" && short(pe + 24)? == 0x20b,
        "not a 64-bit program of Windows"
    );
    let sections = pe + 24 + usize::from(short(pe + 20)?);
    // Where an address of the loaded program lies in the file.
    let in_file = |address: usize| {
        for section in 0..usize::from(short(pe + 6)?) {
            let header = sections + section * 40;
            let start = long(header + 12)?;
            if address >= start && address - start < long(header + 16)? {
                return Ok(long(header + 20)? + (address - start));
            }
        }
        anyhow::bail!("an address is in no section")
    };
    // The seventh data directory: the debug directory.
    let entries = in_file(long(pe + 24 + 160)?)?;
    let mut stamps = vec![pe + 8];
    let mut id = None;
    for entry in (0..long(pe + 24 + 164)? / 28).map(|it| entries + it * 28) {
        bytes(entry, 28)?;
        stamps.push(entry + 4);
        let data = long(entry + 24)?;
        // The CodeView entry.
        if long(entry + 12)? == 2 && bytes(data, 20)?.starts_with(b"RSDS") {
            id = Some(data + 4);
        }
    }
    bytes(pe + 8, 4)?;
    Ok((stamps, id.context("the program names no PDB")?))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program with one section, and its PDB, as the linker leaves them: `id` and `time` differ
    /// from build to build.
    fn linked(id: u8, time: u32) -> (Vec<u8>, Vec<u8>) {
        let mut image = vec![0; 0x400];
        let mut put = |at: usize, value: &[u8]| image[at..at + value.len()].copy_from_slice(value);
        put(0x3c, &0x80u32.to_le_bytes());
        put(0x80, b"PE\0\0");
        put(0x86, &1u16.to_le_bytes()); // one section
        put(0x88, &time.to_le_bytes());
        put(0x94, &240u16.to_le_bytes()); // size of the optional header
        put(0x98, &0x20bu16.to_le_bytes());
        put(0x98 + 160, &0x1000u32.to_le_bytes()); // debug directory: address and size
        put(0x98 + 164, &28u32.to_le_bytes());
        put(0x188 + 12, &0x1000u32.to_le_bytes()); // the section: address, size, place
        put(0x188 + 16, &0x200u32.to_le_bytes());
        put(0x188 + 20, &0x200u32.to_le_bytes());
        put(0x200 + 4, &time.to_le_bytes());
        put(0x200 + 12, &2u32.to_le_bytes()); // CodeView
        put(0x200 + 24, &0x240u32.to_le_bytes());
        put(0x240, b"RSDS");
        put(0x244, &[id; 16]);
        let mut symbols = vec![0; 64];
        symbols[24..28].copy_from_slice(&time.to_le_bytes());
        symbols[32..48].fill(id);
        (image, symbols)
    }

    #[test]
    fn two_builds_become_one_program_and_each_pdb_stays_its_own() {
        let (mut one, mut pdb) = linked(1, 100);
        let (mut two, mut other) = linked(2, 200);
        pin(&mut one, &mut pdb).unwrap();
        pin(&mut two, &mut other).unwrap();
        assert_eq!(one, two);
        assert_eq!(pdb, other);
        assert_eq!(&pdb[32..48], &one[0x244..0x254]);
        assert_eq!(&pdb[24..28], &one[0x88..0x8c]);
        // Once more changes nothing.
        pin(&mut two, &mut other).unwrap();
        assert_eq!(one, two);
    }

    #[test]
    fn the_pdb_of_another_program_is_refused_and_nothing_changes() {
        let (mut image, _) = linked(1, 100);
        let (_, mut other) = linked(2, 200);
        let before = image.clone();
        assert!(pin(&mut image, &mut other).is_err());
        assert_eq!(image, before);
        assert!(pin(&mut image[..0x100], &mut other).is_err());
    }
}
