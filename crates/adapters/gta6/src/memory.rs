//! Image-range checks for reads from the mapped game image (ADR-0020).
//!
//! The M1-002 spike needs only the image-range guard. The full region cache and
//! `VirtualQuery` wrapper land with M2-008; every read of the mapped image goes through
//! [`image_range`] now so the checked path is the only one.

use std::ops::Range;

use crate::error::{Error, Result};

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

#[cfg(test)]
mod tests {
    use super::image_range;

    #[test]
    fn image_range_rejects_overflow_and_out_of_bounds() {
        assert!(image_range(0x100, 0x80, 0x80).is_ok());
        assert!(image_range(0x100, 0x80, 0x81).is_err());
        assert!(image_range(0x100, usize::MAX, 1).is_err());
    }
}
