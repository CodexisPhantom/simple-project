//! Synthetic PE builder shared by the unit tests; never compiled into the crate.

use crate::image::Image;

const E_LFANEW: usize = 0x80;
const OPTIONAL_HEADER_LEN: usize = 0xf0;
const SECTION_TABLE_OFFSET: usize = E_LFANEW + 4 + 20 + OPTIONAL_HEADER_LEN;
const DEBUG_DIRECTORY_RVA: usize = 0x5800;
const CODEVIEW_RVA: usize = 0x5900;
const EXCEPTION_DIRECTORY_RVA: usize = 0x6000;
const TEXT_VA: u32 = 0x1000;
const TEXT_SIZE: u32 = 0x4000;
const RDATA_VA: u32 = 0x5000;
const RDATA_SIZE: u32 = 0x3000;

/// A synthetic 64-bit PE image laid out in mapped address order.
pub(crate) struct TestPe {
    /// The mapped image bytes, indexed by RVA.
    pub bytes: Vec<u8>,
    /// RVA of the `.text` section.
    pub text_va: u32,
    /// Place inside the buffer where the section table starts.
    pub section_table_offset: usize,
    timestamp: u32,
}

impl TestPe {
    /// Build a valid two-section image (`.text` and `.rdata`) with a CodeView record.
    pub fn new(size: usize) -> Self {
        let len = size.max(0x8000);
        let mut bytes = vec![0u8; len];
        bytes[0..2].copy_from_slice(&0x5a4du16.to_le_bytes());
        bytes[0x3c..0x40].copy_from_slice(&(E_LFANEW as u32).to_le_bytes());
        bytes[E_LFANEW..E_LFANEW + 4].copy_from_slice(b"PE\0\0");
        let file_header = E_LFANEW + 4;
        bytes[file_header..file_header + 2].copy_from_slice(&0x8664u16.to_le_bytes());
        bytes[file_header + 2..file_header + 4].copy_from_slice(&2u16.to_le_bytes());
        bytes[file_header + 16..file_header + 18]
            .copy_from_slice(&(OPTIONAL_HEADER_LEN as u16).to_le_bytes());
        let optional = file_header + 20;
        bytes[optional..optional + 2].copy_from_slice(&0x20bu16.to_le_bytes());
        bytes[optional + 56..optional + 60].copy_from_slice(&(len as u32).to_le_bytes());
        bytes[optional + 60..optional + 64].copy_from_slice(&0x400u32.to_le_bytes());
        bytes[optional + 108..optional + 112].copy_from_slice(&16u32.to_le_bytes());

        let mut pe = Self {
            bytes,
            text_va: TEXT_VA,
            section_table_offset: SECTION_TABLE_OFFSET,
            timestamp: 0,
        };
        pe.write_section(0, ".text", TEXT_VA, TEXT_SIZE);
        pe.write_section(1, ".rdata", RDATA_VA, RDATA_SIZE);
        pe.set_debug_directory(DEBUG_DIRECTORY_RVA, 28);
        pe.set_code_view([0u8; 16], 0, "game_scarlett_master.pdb");
        pe
    }

    fn write_section(&mut self, index: usize, name: &str, va: u32, size: u32) {
        let offset = SECTION_TABLE_OFFSET + index * 40;
        let name_bytes = name.as_bytes();
        self.bytes[offset..offset + name_bytes.len()].copy_from_slice(name_bytes);
        self.bytes[offset + 8..offset + 12].copy_from_slice(&size.to_le_bytes());
        self.bytes[offset + 12..offset + 16].copy_from_slice(&va.to_le_bytes());
    }

    fn set_optional_u32(&mut self, optional_offset: usize, value: u32) {
        self.bytes[optional_offset..optional_offset + 4].copy_from_slice(&value.to_le_bytes());
    }

    /// Set the `FileHeader.TimeDateStamp`.
    pub fn set_timestamp(&mut self, timestamp: u32) {
        self.timestamp = timestamp;
        let offset = E_LFANEW + 4 + 4;
        self.bytes[offset..offset + 4].copy_from_slice(&timestamp.to_le_bytes());
    }

    /// Set the debug directory location and size.
    pub fn set_debug_directory(&mut self, rva: usize, size: u32) {
        let optional = E_LFANEW + 4 + 20;
        let dir = optional + 112 + 6 * 8;
        self.set_optional_u32(dir, rva as u32);
        self.set_optional_u32(dir + 4, size);
    }

    /// Set the exception directory location and size.
    pub fn set_exception_directory(&mut self, rva: usize, size: u32) {
        let optional = E_LFANEW + 4 + 20;
        let dir = optional + 112 + 3 * 8;
        self.set_optional_u32(dir, rva as u32);
        self.set_optional_u32(dir + 4, size);
    }

    /// Write one debug directory entry and its CodeView `RSDS` record.
    pub fn set_code_view(&mut self, guid: [u8; 16], age: u32, pdb_name: &str) {
        let entry = DEBUG_DIRECTORY_RVA;
        self.bytes[entry + 12..entry + 16].copy_from_slice(&2u32.to_le_bytes());
        let pdb = pdb_name.as_bytes();
        let data_size = 24 + pdb.len() + 1;
        self.bytes[entry + 16..entry + 20].copy_from_slice(&(data_size as u32).to_le_bytes());
        self.bytes[entry + 20..entry + 24].copy_from_slice(&(CODEVIEW_RVA as u32).to_le_bytes());

        let record = CODEVIEW_RVA;
        self.bytes[record..record + 4].copy_from_slice(b"RSDS");
        self.bytes[record + 4..record + 20].copy_from_slice(&guid);
        self.bytes[record + 20..record + 24].copy_from_slice(&age.to_le_bytes());
        self.bytes[record + 24..record + 24 + pdb.len()].copy_from_slice(pdb);
        self.bytes[record + 24 + pdb.len()] = 0;
    }

    /// Parse the synthetic bytes as an [`Image`].
    pub fn image(&self) -> Image {
        // SAFETY: the `TestPe` owns the bytes and outlives the returned `Image` in every test.
        unsafe { Image::from_mapped(self.bytes.as_ptr(), self.bytes.len()) }
            .expect("synthetic image parses")
    }
}

/// Write a `RUNTIME_FUNCTION` entry into the synthetic exception directory.
pub(crate) fn write_runtime_function(pe: &mut TestPe, index: usize, begin: u32, end: u32) {
    let offset = EXCEPTION_DIRECTORY_RVA + index * 12;
    pe.bytes[offset..offset + 4].copy_from_slice(&begin.to_le_bytes());
    pe.bytes[offset + 4..offset + 8].copy_from_slice(&end.to_le_bytes());
    pe.bytes[offset + 8..offset + 12].copy_from_slice(&0u32.to_le_bytes());
}

/// RVA of the synthetic exception directory.
pub(crate) const fn exception_dir_rva() -> usize {
    EXCEPTION_DIRECTORY_RVA
}
