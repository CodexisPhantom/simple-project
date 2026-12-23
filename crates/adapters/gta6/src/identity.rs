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
        let normalized = normalize_headers(mapped)?;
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
}
