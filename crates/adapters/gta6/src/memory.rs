//! The only reader of game memory (ADR-0020). A read either is known to be possible or does not
//! happen: there is no way back from a fault in the game.

use std::collections::{HashMap, HashSet};
use std::ops::Range;
use std::panic::Location;

use crate::error::{Error, Result};
use crate::raw::{Process, Region};

/// What one entry of the region cache covers.
const CHUNK: usize = 64 * 1024;

/// Validate that `offset..offset+len` lies inside an image of `image_size` bytes.
pub fn image_range(image_size: usize, offset: usize, len: usize) -> Result<Range<usize>> {
    let end = offset.checked_add(len).ok_or(Error::ImageRange {
        offset,
        len,
        size: image_size,
    })?;
    if end > image_size {
        return Err(Error::ImageRange {
            offset,
            len,
            size: image_size,
        });
    }
    Ok(offset..end)
}

/// Borrow `len` bytes at `offset` from a mapped image.
///
/// # Safety
/// `base` must point to `image_size` readable bytes that stay mapped and unchanged for the
/// lifetime of the returned slice.
pub unsafe fn image_bytes<'a>(
    base: *const u8,
    image_size: usize,
    offset: usize,
    len: usize,
) -> Result<&'a [u8]> {
    let range = image_range(image_size, offset, len)?;
    // SAFETY: the caller guarantees `base..base+image_size` is readable; `image_range`
    // proved `range.end <= image_size` and `base` is a valid pointer for that span.
    let bytes = unsafe { std::slice::from_raw_parts(base.add(range.start), len) };
    Ok(bytes)
}

/// Checked reads of the memory of the game.
///
/// What Windows said about a region counts until [`Self::next_tick`]. Within a tick the game thread
/// is ours, but between two of them the game may give memory back.
#[derive(Debug)]
pub struct Memory {
    image: Range<usize>,
    regions: HashMap<usize, Region>,
    complained: HashSet<&'static Location<'static>>,
}

impl Memory {
    /// A reader for the game whose image is mapped at `image`.
    pub fn new(image: Range<usize>) -> Self {
        Self {
            image,
            regions: HashMap::new(),
            complained: HashSet::new(),
        }
    }

    /// Whether `at` is in the image of the game.
    pub fn is_image(&self, at: usize) -> bool {
        self.image.contains(&at)
    }

    /// Forgets which regions can be read.
    pub fn next_tick(&mut self) {
        self.regions.clear();
    }

    /// Whether all of `len` bytes at `at` can be read.
    pub fn region_readable(&mut self, process: &impl Process, at: usize, len: usize) -> bool {
        let Some(end) = at.checked_add(len) else {
            return false;
        };
        if self.image.start <= at && end <= self.image.end {
            return true;
        }
        let mut next = at;
        while next < end {
            match self.region(process, next) {
                Some(region) if region.is_readable && region.end > next => next = region.end,
                _ => return false,
            }
        }
        true
    }

    fn region(&mut self, process: &impl Process, at: usize) -> Option<Region> {
        let chunk = at / CHUNK;
        let known = self.regions.get(&chunk).copied();
        if let Some(region) = known.filter(|region| (region.start..region.end).contains(&at)) {
            return Some(region);
        }
        let region = process.region(at)?;
        self.regions.insert(chunk, region);
        Some(region)
    }

    /// Reads `into.len()` bytes at `at`. A caller that fails is logged the first time.
    #[track_caller]
    pub fn read_bytes(&mut self, process: &impl Process, at: usize, into: &mut [u8]) -> Result<()> {
        let len = into.len();
        if !self.region_readable(process, at, len) {
            let site = Location::caller();
            if self.complained.insert(site) {
                tracing::error!(%site, at = format_args!("{at:#x}"), len, "unreadable game memory");
            }
            return Err(Error::BadRead { at, len });
        }
        // SAFETY: every byte of the range is in the image or in a region that can be read.
        unsafe { process.copy(at, into) };
        Ok(())
    }

    /// Reads `N` bytes at `at`.
    #[track_caller]
    pub fn read_array<const N: usize>(
        &mut self,
        process: &impl Process,
        at: usize,
    ) -> Result<[u8; N]> {
        let mut bytes = [0; N];
        self.read_bytes(process, at, &mut bytes)?;
        Ok(bytes)
    }

    /// Reads a 32-bit number at `at`.
    #[track_caller]
    pub fn read_u32(&mut self, process: &impl Process, at: usize) -> Result<u32> {
        self.read_array(process, at).map(u32::from_le_bytes)
    }

    /// Reads a 64-bit number at `at`.
    #[track_caller]
    pub fn read_u64(&mut self, process: &impl Process, at: usize) -> Result<u64> {
        self.read_array(process, at).map(u64::from_le_bytes)
    }

    /// Reads a pointer at `at`.
    #[track_caller]
    pub fn read_pointer(&mut self, process: &impl Process, at: usize) -> Result<usize> {
        self.read_u64(process, at).map(|pointer| pointer as usize)
    }
}

#[cfg(test)]
mod tests {
    use super::{Memory, image_range};
    use crate::error::Error;
    use crate::raw::Region;
    use crate::test_support::FakeProcess;

    const IMAGE: usize = 0x1_4000_0000;
    const HEAP: usize = 0x2_0000_0000;
    const COMMIT: u32 = 0x1000;
    const READ_WRITE: u32 = 0x04;

    /// An image of 0x2000 bytes and a heap region of as many, each with the numbers from 0 up.
    fn game() -> (FakeProcess, Memory) {
        let mut process = FakeProcess::default();
        let bytes: Vec<u8> = (0..0x2000).map(|at| at as u8).collect();
        process.map(IMAGE, bytes.clone());
        process.map(HEAP, bytes);
        (process, Memory::new(IMAGE..IMAGE + 0x2000))
    }

    #[test]
    fn image_range_rejects_overflow_and_out_of_bounds() {
        assert!(image_range(0x100, 0x80, 0x80).is_ok());
        assert!(image_range(0x100, 0x80, 0x81).is_err());
        assert!(image_range(0x100, usize::MAX, 1).is_err());
    }

    #[test]
    fn read_inside_the_image_succeeds() {
        let (process, mut memory) = game();
        let read = memory.read_u64(&process, IMAGE + 0x10).expect("mapped");
        assert_eq!(read, 0x1716_1514_1312_1110);
        assert_eq!(
            memory.read_u32(&process, IMAGE + 0x1ffc).expect("the end"),
            0xfffe_fdfc
        );
        assert_eq!(process.queries(), 0, "the image needs no question");
        assert!(memory.is_image(IMAGE) && !memory.is_image(IMAGE + 0x2000));
    }

    #[test]
    fn read_outside_any_region_returns_bad_read() {
        let (process, mut memory) = game();
        for (at, len) in [
            (0, 8),
            (HEAP + 0x2000, 8),
            (HEAP + 0x1ffc, 8),
            (usize::MAX, 8),
        ] {
            let error = memory.read_u64(&process, at).expect_err("not mapped");
            assert!(
                matches!(error, Error::BadRead { at: found, len: of } if (found, of) == (at, len)),
                "{error}"
            );
        }
        assert!(memory.read_u64(&process, HEAP + 0x1ff8).is_ok());
    }

    #[test]
    fn a_read_may_span_regions_that_all_can_be_read() {
        let (mut process, mut memory) = game();
        process.map(HEAP + 0x2000, vec![0xee; 0x1000]);
        let read = memory.read_u64(&process, HEAP + 0x1ffc).expect("both");
        assert_eq!(read >> 32, 0xeeee_eeee);
        assert!(!memory.region_readable(&process, HEAP, 0x3001));
    }

    #[test]
    fn guard_page_is_rejected() {
        assert!(Region::new(0, 0x1000, COMMIT, READ_WRITE).is_readable);
        assert!(!Region::new(0, 0x1000, COMMIT, READ_WRITE | 0x100).is_readable);
    }

    /// Windows calls it `PAGE_EXECUTE`: neither that nor `PAGE_NOACCESS` can be read. Memory that
    /// is only reserved cannot either.
    #[test]
    fn write_only_region_is_rejected() {
        for (state, protection) in [(COMMIT, 0x01), (COMMIT, 0x10), (0x2000, 0), (COMMIT, 0)] {
            let region = Region::new(0, 0x1000, state, protection);
            assert!(!region.is_readable, "{state:#x} {protection:#x}");
        }
        for protection in [0x02, 0x04, 0x08, 0x20, 0x40, 0x80] {
            assert!(Region::new(0, 0x1000, COMMIT, protection).is_readable);
        }
    }

    #[test]
    fn region_cache_hit_skips_virtual_query() {
        let (process, mut memory) = game();
        for offset in 0..100 {
            memory.read_u64(&process, HEAP + offset).expect("mapped");
        }
        assert_eq!(process.queries(), 1);
        memory.next_tick();
        memory.read_u64(&process, HEAP).expect("mapped");
        assert_eq!(process.queries(), 2, "asked again in the next tick");
    }

    #[test]
    fn cache_entry_is_invalidated_by_a_different_protection() {
        let (mut process, mut memory) = game();
        assert!(memory.read_u64(&process, HEAP).is_ok());
        process.protect(HEAP);
        memory.next_tick();
        assert!(memory.read_u64(&process, HEAP).is_err());
    }

    #[test]
    fn bad_read_logs_once_per_site() {
        let (process, mut memory) = game();
        for _ in 0..10 {
            assert!(memory.read_u64(&process, 0).is_err());
        }
        assert_eq!(memory.complained.len(), 1);
        assert!(memory.read_u32(&process, 0).is_err());
        assert_eq!(memory.complained.len(), 2, "another line of code");
    }
}
