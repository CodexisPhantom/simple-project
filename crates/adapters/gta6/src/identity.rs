//! Build identity: PE `TimeDateStamp` plus SHA-256 of the headers and the CodeView record
//! (ADR-0022, game-adapter.md §6).

use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::image::{self, Image};

const HEX: &[u8; 16] = b"0123456789abcdef";

/// The identity of a mapped game build.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct BuildId {
    /// PE `FileHeader.TimeDateStamp`.
    pub timestamp: u32,
    /// SHA-256 of `e_lfanew .. OptionalHeader.SizeOfHeaders`.
    pub headers_sha256: [u8; 32],
    /// The CodeView GUID, little-endian as stored.
    pub guid: [u8; 16],
    /// The CodeView age.
    pub age: u32,
}

impl BuildId {
    /// Compute the identity from the mapped image (never from `.text`, which layers patch).
    ///
    /// The header block is hashed with the fields a layer or the Windows loader rewrites
    /// zeroed (see [`normalize_headers`]); the rest of `e_lfanew .. SizeOfHeaders` is hashed
    /// as mapped.
    pub fn compute(image: &Image) -> Result<Self> {
        let code_view = image.code_view().ok_or(Error::MissingCodeView)?;
        let range = image.headers_range();
        if range.end < range.start {
            return Err(Error::InvalidImage {
                reason: "SizeOfHeaders is before e_lfanew",
            });
        }
        let mapped = image.bytes_at(range.start, range.end - range.start)?;
        let mut original = mapped.to_vec();
        undo_conversion(&mut original);
        let normalized = normalize_headers(&original)?;
        let headers_sha256: [u8; 32] = Sha256::digest(&normalized).into();
        Ok(Self {
            timestamp: image.timestamp(),
            headers_sha256,
            guid: code_view.guid,
            age: code_view.age,
        })
    }

    /// The same from the bytes of the executable, without running it.
    pub fn of_file(file: &[u8]) -> Result<Self> {
        let mapped = image::lay_out(file)?;
        // SAFETY: `mapped` holds exactly `len` readable bytes and lives longer than the image.
        let image = unsafe { Image::from_mapped(mapped.as_ptr(), mapped.len()) }?;
        Self::compute(&image)
    }

    /// The build data file stem: `<timestamp>-<first 16 hex of headers_sha256>`.
    pub fn stem(&self) -> String {
        let hex = encode_hex(&self.headers_sha256[..8]);
        format!("{}-{hex}", self.timestamp)
    }

    /// The full 64-character lowercase hex of `headers_sha256`.
    pub fn headers_hex(&self) -> String {
        encode_hex(&self.headers_sha256)
    }

    /// The 32-character lowercase hex of the CodeView GUID as stored.
    pub fn guid_hex(&self) -> String {
        encode_hex(&self.guid)
    }

    /// The status-file `image_hash` form: `sha256:<64 hex>`.
    pub fn image_hash(&self) -> String {
        format!("sha256:{}", self.headers_hex())
    }
}

/// Zero the header fields that a layer's image preparation or the Windows loader rewrites.
///
/// larp and its forks (`third_party/vodka/crates/larp-loader/src/prepare.rs:52-84`) patch
/// `Characteristics`, `AddressOfEntryPoint`, `CheckSum`, `DllCharacteristics`, the import and
/// bound-import data directories before mapping; Windows writes the relocated `ImageBase` into
/// the mapped header. Zeroing those fields is intended to keep the hash equal to the on-disk
/// original and independent of ASLR and the layer (ADR-0022 amendment; the design is justified
/// offline by that source and covered by the unit test below, while the in-game verification is
/// pending).
fn normalize_headers(headers: &[u8]) -> Result<Vec<u8>> {
    const FILE_HEADER_CHARACTERISTICS: usize = 4 + 18;
    const OPTIONAL_HEADER: usize = 4 + 20;
    const MASKED_FIELDS: [(usize, usize); 7] = [
        (FILE_HEADER_CHARACTERISTICS, 2),
        (OPTIONAL_HEADER + 16, 4),
        (OPTIONAL_HEADER + 24, 8),
        (OPTIONAL_HEADER + 64, 4),
        (OPTIONAL_HEADER + 70, 2),
        (OPTIONAL_HEADER + 112 + 8, 8),
        (OPTIONAL_HEADER + 112 + 11 * 8, 8),
    ];
    let mut normalized = headers.to_vec();
    for (offset, len) in MASKED_FIELDS {
        let Some(field) = normalized.get_mut(offset..offset + len) else {
            return Err(Error::InvalidImage {
                reason: "header block is too short for normalization",
            });
        };
        field.fill(0);
    }
    Ok(normalized)
}

/// Takes back what the setup of Larp More Better does to the headers when it makes a program of the
/// game: sections with names in `.nv` behind those of the game, a larger `SizeOfImage`, and the
/// exception directory in one of those sections (game-adapter.md §6). The original values follow from
/// the sections of the game, so any other change still gives another hash. Headers without such a
/// section stay as they are.
fn undo_conversion(headers: &mut [u8]) {
    const SECTION: usize = 40;
    const OPTIONAL_HEADER: usize = 4 + 20;
    const SIZE_OF_IMAGE: usize = OPTIONAL_HEADER + 56;
    const EXCEPTIONS: usize = OPTIONAL_HEADER + 112 + 3 * 8;

    fn value(bytes: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(*bytes.get(at..)?.first_chunk()?))
    }
    let undone = || {
        let mut out = headers.to_vec();
        let count = usize::from(u16::from_le_bytes(*out.get(6..)?.first_chunk()?));
        let optional = usize::from(u16::from_le_bytes(*out.get(20..)?.first_chunk()?));
        let table = OPTIONAL_HEADER + optional;
        let sections = out.get_mut(table..table + count * SECTION)?;
        let added = sections.rchunks_exact_mut(SECTION);
        let added = added.take_while(|it| it.starts_with(b".nv"));
        let added = added.map(|it| it.fill(0)).count();
        if added == 0 {
            return None;
        }
        let game = out.get(table..table + (count - added) * SECTION)?;
        let game: Vec<_> = game
            .as_chunks::<SECTION>()
            .0
            .iter()
            .map(|it| Some((it.starts_with(b".pdata\0"), value(it, 8)?, value(it, 12)?)))
            .collect::<Option<_>>()?;
        let &(_, size, start) = game.last()?;
        let alignment = value(&out, OPTIONAL_HEADER + 32)?;
        let end = start
            .checked_add(size)?
            .checked_next_multiple_of(alignment)?;
        let &(_, size, start) = game.iter().find(|(is_exceptions, ..)| *is_exceptions)?;

        out[6..8].copy_from_slice(&u16::try_from(count - added).ok()?.to_le_bytes());
        for (at, value) in [
            (SIZE_OF_IMAGE, end),
            (EXCEPTIONS, start),
            (EXCEPTIONS + 4, size),
        ] {
            out.get_mut(at..at + 4)?
                .copy_from_slice(&value.to_le_bytes());
        }
        Some(out)
    };
    if let Some(undone) = undone() {
        headers.copy_from_slice(&undone);
    }
}

fn encode_hex(bytes: &[u8]) -> String {
    let mut out = String::with_capacity(bytes.len() * 2);
    for &byte in bytes {
        out.push(HEX[(byte >> 4) as usize] as char);
        out.push(HEX[(byte & 0x0f) as usize] as char);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::BuildId;
    use crate::test_support::TestPe;

    const GUID: [u8; 16] = [
        0xba, 0x12, 0x69, 0x2a, 0x4f, 0xeb, 0x7f, 0x42, 0x4c, 0x4c, 0x44, 0x20, 0x50, 0x44, 0x42,
        0x2e,
    ];

    #[test]
    fn headers_hash_ignores_text() {
        let mut pe = TestPe::new(0x8000);
        pe.set_timestamp(1_794_606_036);
        pe.set_code_view(GUID, 1, "X:/build/game_scarlett_master.pdb");
        let before = BuildId::compute(&pe.image()).expect("identity");
        let text_offset = pe.text_va as usize;
        for byte in &mut pe.bytes[text_offset..text_offset + 0x40] {
            *byte ^= 0xa5;
        }
        let after = BuildId::compute(&pe.image()).expect("identity");
        assert_eq!(before, after);
        assert_eq!(before.timestamp, 1_794_606_036);
        assert_eq!(before.guid, GUID);
        assert_eq!(before.age, 1);
        assert_eq!(before.stem().len(), 10 + 1 + 16);
    }

    #[test]
    fn headers_hash_ignores_loader_and_prepare_patches() {
        let mut pe = TestPe::new(0x8000);
        pe.set_timestamp(1_794_606_036);
        pe.set_code_view(GUID, 1, "X:/build/game_scarlett_master.pdb");
        let before = BuildId::compute(&pe.image()).expect("identity");
        let e = 0x80usize;
        // larp prepare: Characteristics, entry point, checksum, DllCharacteristics, import
        // and bound-import directories; Windows loader: relocated ImageBase.
        for (offset, len) in [
            (e + 4 + 18, 2),
            (e + 24 + 16, 4),
            (e + 24 + 24, 8),
            (e + 24 + 64, 4),
            (e + 24 + 70, 2),
            (e + 24 + 112 + 8, 8),
            (e + 24 + 112 + 11 * 8, 8),
        ] {
            for byte in &mut pe.bytes[offset..offset + len] {
                *byte = 0x5c;
            }
        }
        let after = BuildId::compute(&pe.image()).expect("identity");
        assert_eq!(before, after);
    }

    #[test]
    fn headers_hash_covers_the_section_table() {
        let mut pe = TestPe::new(0x8000);
        pe.set_timestamp(1_794_606_036);
        pe.set_code_view(GUID, 1, "X:/build/game_scarlett_master.pdb");
        let before = BuildId::compute(&pe.image()).expect("identity");
        let section_byte = pe.section_table_offset + 12;
        pe.bytes[section_byte] ^= 0x01;
        let after = BuildId::compute(&pe.image()).expect("identity");
        assert_ne!(before, after);
    }

    /// The game as `scarlett-gut` of Larp More Better 0.9.0 leaves its headers.
    #[test]
    fn a_game_that_was_made_a_program_is_the_same_build() {
        const OPTIONAL: usize = 0x80 + 24;
        let put = |pe: &mut TestPe, at: usize, value: u32| {
            pe.bytes[at..at + 4].copy_from_slice(&value.to_le_bytes());
        };
        let mut pe = TestPe::new(0x10000);
        pe.set_timestamp(1_794_606_036);
        pe.set_code_view(GUID, 1, "X:/build/game_scarlett_master.pdb");
        pe.bytes[0x86] = 3;
        pe.write_section(2, ".pdata", 0x8000, 0x0ff4);
        pe.set_exception_directory(0x8000, 0x0ff4);
        put(&mut pe, OPTIONAL + 32, 0x1000);
        put(&mut pe, OPTIONAL + 56, 0x9000);
        let before = BuildId::compute(&pe.image()).expect("identity");

        pe.bytes[0x86] = 6;
        pe.write_section(3, ".nvid", 0x9000, 0x20);
        pe.write_section(4, ".nvi", 0xa000, 0x1800);
        pe.write_section(5, ".nvpd", 0xc000, 0x100c);
        pe.set_exception_directory(0xc000, 0x100c);
        put(&mut pe, OPTIONAL + 56, 0xe000);
        assert_eq!(BuildId::compute(&pe.image()).expect("identity"), before);

        // Only that is taken back: a change to a section of the game stays one.
        let mut other = TestPe::new(0x10000);
        other.bytes.copy_from_slice(&pe.bytes);
        other.write_section(1, ".rdata", 0x5000, 0x2fff);
        assert_ne!(BuildId::compute(&other.image()).expect("identity"), before);
        // Neither is a section that somebody else has added.
        pe.write_section(5, ".mine", 0xc000, 0x100c);
        assert_ne!(BuildId::compute(&pe.image()).expect("identity"), before);
    }
}
