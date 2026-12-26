//! The mapped PE image view: headers, sections, exception directory and CodeView record.
//!
//! Every byte is read through [`crate::memory::image_bytes`]'s image-range check; a malformed
//! header or directory can only produce an error or no CodeView record, never an out-of-image
//! read.

use std::ops::Range;

use crate::error::{Error, Result};
use crate::memory;

const DOS_HEADER_LEN: usize = 64;
const DOS_MAGIC: u16 = 0x5A4D;
const PE_SIGNATURE: &[u8; 4] = b"PE\0\0";
const PE32_PLUS_MAGIC: u16 = 0x20B;
const FILE_HEADER_LEN: usize = 20;
const OPTIONAL_HEADER_MIN: usize = 112;
const SECTION_HEADER_LEN: usize = 40;
const DATA_DIRECTORY_LEN: usize = 8;
const EXCEPTION_DIRECTORY_INDEX: usize = 3;
const DEBUG_DIRECTORY_INDEX: usize = 6;
const DEBUG_DIRECTORY_LEN: usize = 28;
const DEBUG_TYPE_CODEVIEW: u32 = 2;
const CODEVIEW_HEADER_LEN: usize = 24;
const RUNTIME_FUNCTION_LEN: usize = 12;

/// One mapped PE section header.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Section {
    /// Section name without trailing NUL bytes.
    pub name: String,
    /// Virtual address relative to the image base.
    pub virtual_address: u32,
    /// Virtual size in bytes.
    pub virtual_size: u32,
}

/// The `RSDS` CodeView record of a mapped image.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CodeView {
    /// The 16-byte GUID as stored in the record.
    pub guid: [u8; 16],
    /// The CodeView age.
    pub age: u32,
    /// The NUL-terminated PDB path.
    pub pdb_name: String,
}

/// A parsed view of a mapped 64-bit PE image.
#[derive(Clone, Debug)]
pub struct Image {
    base: *const u8,
    size: usize,
    e_lfanew: usize,
    size_of_headers: usize,
    size_of_image: usize,
    timestamp: u32,
    sections: Vec<Section>,
    exception_directory: (u32, u32),
    code_view: Option<CodeView>,
}

/// The bytes of a PE file as the Windows loader maps them, without running or relocating it.
pub fn lay_out(file: &[u8]) -> Result<Vec<u8>> {
    const CUT: Error = Error::InvalidImage {
        reason: "the file is shorter than its headers say",
    };
    let part = |at: usize, len: usize| file.get(at..at.checked_add(len)?);
    let u32_at = |at: usize| {
        let bytes = part(at, 4).and_then(|it| it.first_chunk());
        Ok::<_, Error>(u32::from_le_bytes(*bytes.ok_or(CUT)?) as usize)
    };
    let u16_at = |at: usize| Ok::<_, Error>(u32_at(at)? & 0xffff);
    let nt = u32_at(0x3c)?;
    let optional = nt + 4 + FILE_HEADER_LEN;
    let first_section = optional + u16_at(nt + 20)?;
    let headers = part(0, u32_at(optional + 60)?).ok_or(CUT)?;

    let mut mapped = vec![0; u32_at(optional + 56)?];
    let mut put = |at: usize, bytes: &[u8]| {
        let to = mapped
            .get_mut(at..)
            .and_then(|it| it.get_mut(..bytes.len()));
        to.ok_or(CUT)?.copy_from_slice(bytes);
        Ok(())
    };
    put(0, headers)?;
    for index in 0..u16_at(nt + 6)? {
        let header = first_section + index * SECTION_HEADER_LEN;
        let len = u32_at(header + 16)?.min(u32_at(header + 8)?);
        let bytes = part(u32_at(header + 20)?, len).ok_or(CUT)?;
        put(u32_at(header + 12)?, bytes)?;
    }
    Ok(mapped)
}

impl Image {
    /// Parse the headers of the mapped PE image at `base` covering `size` readable bytes.
    ///
    /// # Safety
    /// `base` must point to a readable mapping of at least `size` bytes that stays valid for
    /// as long as the returned [`Image`] is used.
    pub unsafe fn from_mapped(base: *const u8, size: usize) -> Result<Self> {
        if base.is_null() {
            return Err(Error::InvalidImage {
                reason: "null image base",
            });
        }
        // SAFETY: the caller guarantees `base..base+size` is readable; the DOS header is
        // checked against `size` by `image_bytes`.
        let dos = unsafe { memory::image_bytes(base, size, 0, DOS_HEADER_LEN)? };
        let magic = u16::from_le_bytes([dos[0], dos[1]]);
        if magic != DOS_MAGIC {
            return Err(Error::InvalidImage {
                reason: "missing MZ signature",
            });
        }
        let e_lfanew = u32::from_le_bytes([dos[0x3c], dos[0x3d], dos[0x3e], dos[0x3f]]) as usize;
        if e_lfanew < DOS_HEADER_LEN {
            return Err(Error::InvalidImage {
                reason: "e_lfanew overlaps the DOS header",
            });
        }
        let nt_offset = e_lfanew.checked_add(4).ok_or(Error::InvalidImage {
            reason: "e_lfanew overflow",
        })?;
        // SAFETY: same readable mapping guarantee; the range is checked against `size`.
        let signature = unsafe { memory::image_bytes(base, size, e_lfanew, 4)? };
        if signature != PE_SIGNATURE {
            return Err(Error::InvalidImage {
                reason: "missing PE signature",
            });
        }
        // SAFETY: same readable mapping guarantee; the range is checked against `size`.
        let file_header = unsafe { memory::image_bytes(base, size, nt_offset, FILE_HEADER_LEN)? };
        let number_of_sections = u16::from_le_bytes([file_header[2], file_header[3]]) as usize;
        let timestamp = u32::from_le_bytes([
            file_header[4],
            file_header[5],
            file_header[6],
            file_header[7],
        ]);
        let size_of_optional = u16::from_le_bytes([file_header[16], file_header[17]]) as usize;
        if size_of_optional < OPTIONAL_HEADER_MIN {
            return Err(Error::InvalidImage {
                reason: "optional header is shorter than 112 bytes",
            });
        }
        let optional_offset =
            nt_offset
                .checked_add(FILE_HEADER_LEN)
                .ok_or(Error::InvalidImage {
                    reason: "optional header offset overflow",
                })?;
        let optional_end =
            optional_offset
                .checked_add(size_of_optional)
                .ok_or(Error::InvalidImage {
                    reason: "optional header end overflow",
                })?;
        if optional_end > size {
            return Err(Error::InvalidImage {
                reason: "truncated PE headers",
            });
        }
        // SAFETY: same readable mapping guarantee; `optional_end <= size` was just checked.
        let optional =
            unsafe { memory::image_bytes(base, size, optional_offset, size_of_optional)? };
        let optional_magic = u16::from_le_bytes([optional[0], optional[1]]);
        if optional_magic != PE32_PLUS_MAGIC {
            return Err(Error::InvalidImage {
                reason: "not a PE32+ image",
            });
        }
        let size_of_image =
            u32::from_le_bytes([optional[56], optional[57], optional[58], optional[59]]) as usize;
        let size_of_headers =
            u32::from_le_bytes([optional[60], optional[61], optional[62], optional[63]]) as usize;
        if size_of_image == 0 || size_of_image > size {
            return Err(Error::InvalidImage {
                reason: "SizeOfImage is zero or exceeds the mapped image",
            });
        }
        if size_of_headers < e_lfanew || size_of_headers > size {
            return Err(Error::InvalidImage {
                reason: "SizeOfHeaders is outside the mapped image",
            });
        }
        let rva_count =
            u32::from_le_bytes([optional[108], optional[109], optional[110], optional[111]])
                as usize;
        let available = (size_of_optional - OPTIONAL_HEADER_MIN) / DATA_DIRECTORY_LEN;
        let directory_count = available.min(rva_count).min(16);
        let mut exception_directory = (0, 0);
        let mut debug_directory = (0, 0);
        for index in 0..directory_count {
            let offset = OPTIONAL_HEADER_MIN + index * DATA_DIRECTORY_LEN;
            let rva = u32::from_le_bytes([
                optional[offset],
                optional[offset + 1],
                optional[offset + 2],
                optional[offset + 3],
            ]);
            let dir_size = u32::from_le_bytes([
                optional[offset + 4],
                optional[offset + 5],
                optional[offset + 6],
                optional[offset + 7],
            ]);
            if index == EXCEPTION_DIRECTORY_INDEX {
                exception_directory = (rva, dir_size);
            }
            if index == DEBUG_DIRECTORY_INDEX {
                debug_directory = (rva, dir_size);
            }
        }
        let section_table_offset = optional_end;
        let section_bytes =
            number_of_sections
                .checked_mul(SECTION_HEADER_LEN)
                .ok_or(Error::InvalidImage {
                    reason: "section table size overflow",
                })?;
        let section_table_end =
            section_table_offset
                .checked_add(section_bytes)
                .ok_or(Error::InvalidImage {
                    reason: "section table end overflow",
                })?;
        if section_table_end > size {
            return Err(Error::InvalidImage {
                reason: "truncated section table",
            });
        }
        // SAFETY: same readable mapping guarantee; `section_table_end <= size` was checked.
        let section_table =
            unsafe { memory::image_bytes(base, size, section_table_offset, section_bytes)? };
        let mut sections = Vec::with_capacity(number_of_sections);
        for entry in section_table.as_chunks::<SECTION_HEADER_LEN>().0 {
            let raw_name = &entry[..8];
            let name_len = raw_name.iter().position(|&byte| byte == 0).unwrap_or(8);
            let name = String::from_utf8_lossy(&raw_name[..name_len]).into_owned();
            let virtual_size = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]);
            let virtual_address = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]);
            sections.push(Section {
                name,
                virtual_address,
                virtual_size,
            });
        }

        // SAFETY: same readable mapping guarantee for `base..base+size`; parse_code_view
        // bounds-checks every range against `size` and `size_of_image` before reading.
        let code_view = unsafe { parse_code_view(base, size, size_of_image, debug_directory) };

        Ok(Self {
            base,
            size,
            e_lfanew,
            size_of_headers,
            size_of_image,
            timestamp,
            sections,
            exception_directory,
            code_view,
        })
    }

    /// Base address of the mapped image.
    pub fn base(&self) -> *const u8 {
        self.base
    }

    /// Size of the mapped image available for checked reads.
    pub fn size(&self) -> usize {
        self.size
    }

    /// `OptionalHeader.SizeOfImage` from the headers.
    pub fn size_of_image(&self) -> usize {
        self.size_of_image
    }

    /// PE `FileHeader.TimeDateStamp`.
    pub fn timestamp(&self) -> u32 {
        self.timestamp
    }

    /// Parsed section headers in table order.
    pub fn sections(&self) -> &[Section] {
        &self.sections
    }

    /// The `.text` section, when present.
    pub fn text_section(&self) -> Option<&Section> {
        self.sections.iter().find(|section| section.name == ".text")
    }

    /// Where in the image the only run of bytes of `.text` begins that fits `pattern`, in which
    /// `None` fits any byte. `None` when nothing fits, and when two runs do.
    pub fn find(&self, pattern: &[Option<u8>]) -> Option<usize> {
        let text = self.text_section()?;
        let (start, len) = (text.virtual_address as usize, text.virtual_size as usize);
        let code = self.bytes_at(start, len).ok()?;
        if pattern.is_empty() {
            return None;
        }
        let fits = |run: &[u8]| {
            let mut bytes = run.iter().zip(pattern);
            bytes.all(|(byte, want)| want.is_none_or(|want| want == *byte))
        };
        let mut found = code.windows(pattern.len()).enumerate();
        let mut found = found.by_ref().filter(|(_, run)| fits(run));
        let (at, _) = found.next()?;
        found.next().is_none().then_some(start + at)
    }

    /// The first valid CodeView `RSDS` record, when present.
    pub fn code_view(&self) -> Option<&CodeView> {
        self.code_view.as_ref()
    }

    /// The exception directory `(VirtualAddress, Size)`.
    pub fn exception_directory(&self) -> (u32, u32) {
        self.exception_directory
    }

    /// Number of `RUNTIME_FUNCTION` entries in the exception directory.
    pub fn pdata_entries(&self) -> usize {
        self.exception_directory.1 as usize / RUNTIME_FUNCTION_LEN
    }

    /// Checked borrow inside the mapped image.
    pub(crate) fn bytes_at(&self, offset: usize, len: usize) -> Result<&[u8]> {
        // SAFETY: `Image::from_mapped` guarantees `base..base+self.size` is readable for as
        // long as this image is alive; `image_bytes` validates the requested range against
        // `self.size` first.
        unsafe { memory::image_bytes(self.base, self.size, offset, len) }
    }

    /// Header byte range hashed by the build identity.
    pub(crate) fn headers_range(&self) -> Range<usize> {
        self.e_lfanew..self.size_of_headers
    }
}

/// Read and decode the first valid CodeView `RSDS` record from the debug directory.
///
/// # Safety
/// `base` must cover `size` readable bytes for the duration of the call.
unsafe fn parse_code_view(
    base: *const u8,
    size: usize,
    size_of_image: usize,
    debug_directory: (u32, u32),
) -> Option<CodeView> {
    let (directory_rva, directory_size) = debug_directory;
    if directory_rva == 0 || (directory_size as usize) < DEBUG_DIRECTORY_LEN {
        return None;
    }
    let directory_end = (directory_rva as usize).checked_add(directory_size as usize)?;
    if directory_end > size_of_image {
        return None;
    }
    let count = directory_size as usize / DEBUG_DIRECTORY_LEN;
    let directory_bytes = count.checked_mul(DEBUG_DIRECTORY_LEN)?;
    // SAFETY: caller guarantees `base..base+size` is readable; `directory_end <=
    // size_of_image <= size` and `image_bytes` re-checks the range.
    let directory =
        unsafe { memory::image_bytes(base, size, directory_rva as usize, directory_bytes).ok()? };
    for entry in directory.as_chunks::<DEBUG_DIRECTORY_LEN>().0 {
        let kind = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]);
        if kind != DEBUG_TYPE_CODEVIEW {
            continue;
        }
        let data_size = u32::from_le_bytes([entry[16], entry[17], entry[18], entry[19]]) as usize;
        let data_rva = u32::from_le_bytes([entry[20], entry[21], entry[22], entry[23]]) as usize;
        if data_rva == 0 || data_size <= CODEVIEW_HEADER_LEN {
            continue;
        }
        let Some(data_end) = data_rva.checked_add(data_size) else {
            continue;
        };
        if data_end > size_of_image {
            continue;
        }
        // SAFETY: caller guarantees `base..base+size` is readable; `data_end <=
        // size_of_image <= size`, and `image_bytes` re-checks the range.
        let Ok(data) = (unsafe { memory::image_bytes(base, size, data_rva, data_size) }) else {
            continue;
        };
        if &data[..4] != b"RSDS" {
            continue;
        }
        let mut guid = [0u8; 16];
        guid.copy_from_slice(&data[4..20]);
        let age = u32::from_le_bytes([data[20], data[21], data[22], data[23]]);
        let path = &data[CODEVIEW_HEADER_LEN..];
        let Some(nul) = path.iter().position(|&byte| byte == 0) else {
            continue;
        };
        let pdb_name = String::from_utf8_lossy(&path[..nul]).into_owned();
        return Some(CodeView {
            guid,
            age,
            pdb_name,
        });
    }
    None
}

#[cfg(test)]
mod tests {
    use super::Image;
    use crate::error::Error;
    use crate::test_support::TestPe;

    const OPTIONAL_HEADER: usize = 0x80 + 4 + 20;
    const OPTIONAL_MAGIC: usize = OPTIONAL_HEADER;
    const SIZE_OF_IMAGE_FIELD: usize = OPTIONAL_HEADER + 56;
    const SIZE_OF_HEADERS_FIELD: usize = OPTIONAL_HEADER + 60;
    const SECTION_TABLE_OFFSET: usize = OPTIONAL_HEADER + 0xf0;
    const DEBUG_ENTRY: usize = 0x5800;
    const PDB_NAME: &str = "game_scarlett_master.pdb";

    fn parse_error(bytes: &[u8]) -> Error {
        // SAFETY: `bytes` is readable for its length for the duration of the call; malformed
        // inputs return an error before any `Image` is kept.
        match unsafe { Image::from_mapped(bytes.as_ptr(), bytes.len()) } {
            Ok(_) => panic!("malformed image parsed"),
            Err(error) => error,
        }
    }

    #[test]
    fn a_pattern_is_found_only_where_one_run_of_the_code_fits() {
        let mut pe = TestPe::new(0x8000);
        let at = pe.text_va as usize + 0x40;
        pe.bytes[at..at + 4].copy_from_slice(&[0x48, 0x83, 0xec, 0x28]);
        let pattern = [Some(0x48), None, Some(0xec), Some(0x28)];
        assert_eq!(pe.image().find(&pattern), Some(at));
        assert_eq!(pe.image().find(&[Some(0x48), Some(0x00)]), None);
        assert_eq!(pe.image().find(&[]), None);
        // Twice is nowhere.
        let again = at + 0x80;
        pe.bytes[again..again + 4].copy_from_slice(&[0x48, 0x89, 0xec, 0x28]);
        assert_eq!(pe.image().find(&pattern), None);
    }

    #[test]
    fn parses_sections_and_code_view() {
        let mut pe = TestPe::new(0x8000);
        pe.set_code_view([0x11; 16], 7, "X:/build/game_scarlett_master.pdb");
        let image = pe.image();
        assert_eq!(image.size_of_image(), 0x8000);
        assert_eq!(
            image.text_section().map(|section| section.name.as_str()),
            Some(".text")
        );
        let code_view = image.code_view().expect("code view");
        assert_eq!(code_view.guid, [0x11; 16]);
        assert_eq!(code_view.age, 7);
        assert_eq!(code_view.pdb_name, "X:/build/game_scarlett_master.pdb");
    }

    #[test]
    fn rejects_a_truncated_dos_header() {
        let bytes = vec![0u8; 32];
        let error = parse_error(&bytes);
        assert!(matches!(error, Error::ImageRange { .. }), "{error}");
    }

    #[test]
    fn rejects_a_truncated_nt_header() {
        let pe = TestPe::new(0x8000);
        let bytes = &pe.bytes[..0x8c];
        let error = parse_error(bytes);
        assert!(matches!(error, Error::ImageRange { .. }), "{error}");
    }

    #[test]
    fn rejects_a_truncated_optional_header() {
        let mut pe = TestPe::new(0x8000);
        pe.bytes.truncate(0x100);
        let error = parse_error(&pe.bytes);
        assert!(
            matches!(error, Error::InvalidImage { reason } if reason == "truncated PE headers"),
            "{error}"
        );
    }

    #[test]
    fn rejects_a_truncated_section_table() {
        let mut pe = TestPe::new(0x8000);
        let truncated_len = 0x1c0;
        pe.bytes[SIZE_OF_IMAGE_FIELD..SIZE_OF_IMAGE_FIELD + 4]
            .copy_from_slice(&(truncated_len as u32).to_le_bytes());
        pe.bytes[SIZE_OF_HEADERS_FIELD..SIZE_OF_HEADERS_FIELD + 4]
            .copy_from_slice(&(SECTION_TABLE_OFFSET as u32).to_le_bytes());
        pe.bytes.truncate(truncated_len);
        let error = parse_error(&pe.bytes);
        assert!(
            matches!(error, Error::InvalidImage { reason } if reason == "truncated section table"),
            "{error}"
        );
    }

    #[test]
    fn rejects_a_non_pe32_plus_optional_header() {
        let mut pe = TestPe::new(0x8000);
        pe.bytes[OPTIONAL_MAGIC..OPTIONAL_MAGIC + 2].copy_from_slice(&0x10bu16.to_le_bytes());
        let error = parse_error(&pe.bytes);
        assert!(
            matches!(error, Error::InvalidImage { reason } if reason == "not a PE32+ image"),
            "{error}"
        );
    }

    #[test]
    fn ignores_debug_directory_outside_size_of_image() {
        let mut pe = TestPe::new(0x8000);
        pe.set_debug_directory(0x7ff0, 28);
        let image = pe.image();
        assert!(image.code_view().is_none());
    }

    #[test]
    fn ignores_code_view_record_outside_size_of_image() {
        let mut pe = TestPe::new(0x8000);
        pe.bytes[DEBUG_ENTRY + 20..DEBUG_ENTRY + 24].copy_from_slice(&0x7ff0u32.to_le_bytes());
        let image = pe.image();
        assert!(image.code_view().is_none());
    }

    #[test]
    fn ignores_a_pdb_path_without_a_nul_terminator() {
        let mut pe = TestPe::new(0x8000);
        let data_size = (24 + PDB_NAME.len()) as u32;
        pe.bytes[DEBUG_ENTRY + 16..DEBUG_ENTRY + 20].copy_from_slice(&data_size.to_le_bytes());
        let image = pe.image();
        assert!(image.code_view().is_none());
    }
}
