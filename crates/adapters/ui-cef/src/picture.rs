//! The picture of the pages in memory that the client makes and both processes map, where there are
//! no shared textures (Linux, ui.md §3).
//!
//! Three slots, one picture each. The helper has one and writes into it, the client has one and reads
//! it, and the third lies in the middle. Either side swaps its own with the middle one in one atomic
//! step: neither ever waits for the other, and the client never reads a slot that the helper writes.
//!
//! Nothing of the helper is trusted: the number of a slot and the size of its picture are checked
//! before they are used. A helper that writes where it may not can show a half-new picture, nothing
//! worse.

use std::marker::PhantomData;
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};

/// The longest side of a picture (ui.md §4).
pub const MAX_SIDE: u32 = 16384;
/// The most pixels of a picture (ui.md §4).
pub const MAX_PIXELS: u32 = 7680 * 4320;

const HEADER: usize = 4096;
/// In the word of the middle slot: the helper put it there, and the client has not taken it.
const NEW: u32 = 4;
/// More changed parts than this count as the one rectangle around them.
const MOST_PARTS: usize = 8;

/// At the start of the memory. All zero is an empty one.
#[repr(C)]
struct Header {
    middle: AtomicU32,
    sizes: [Size; 3],
}

/// What lies in one slot.
#[repr(C)]
struct Size {
    width: AtomicU32,
    height: AtomicU32,
    /// How many pictures had been made when this one was. 0: none yet.
    generation: AtomicU64,
}

const fn slot_length(max_pixels: u32) -> usize {
    (max_pixels as usize * 4).next_multiple_of(HEADER)
}

/// How long memory for pictures of up to `max_pixels` is.
pub const fn length(max_pixels: u32) -> usize {
    HEADER + 3 * slot_length(max_pixels)
}

/// Memory for pictures, as one of the two sides holds it.
pub struct Memory {
    start: NonNull<u8>,
    max_pixels: u32,
    /// What gives the memory back when this goes.
    _owner: Box<dyn Send>,
}

// SAFETY: the memory lives as long as the owner that goes with it, and no thread has a claim on it.
unsafe impl Send for Memory {}

impl Memory {
    /// # Safety
    /// `start` is aligned to 8 bytes and has [`length`]`(max_pixels)` bytes that can be read and
    /// written for as long as `owner` lives.
    pub unsafe fn new(start: NonNull<u8>, max_pixels: u32, owner: Box<dyn Send>) -> Self {
        Self {
            start,
            max_pixels,
            _owner: owner,
        }
    }

    fn header(&self) -> &Header {
        // SAFETY: the start is aligned and long enough, every bit pattern is a valid header, and all
        // of it is atomic, so the other process may write it at any time.
        unsafe { self.start.cast::<Header>().as_ref() }
    }

    fn slot(&self, number: usize) -> *mut u8 {
        assert!(number < 3);
        // SAFETY: the three slots follow the header within the length of the memory.
        unsafe {
            self.start
                .as_ptr()
                .add(HEADER + number * slot_length(self.max_pixels))
        }
    }

    /// The bytes of a picture of this size, if it has a place here.
    fn bytes(&self, width: u32, height: u32) -> Option<usize> {
        let fits = (1..=MAX_SIDE).contains(&width) && (1..=MAX_SIDE).contains(&height);
        let pixels = width.checked_mul(height)?;
        (fits && pixels <= self.max_pixels).then_some(pixels as usize * 4)
    }
}

/// A rectangle of a picture, in pixels.
#[derive(Clone, Copy, Debug)]
pub struct Rect {
    /// Left edge.
    pub x: i32,
    /// Top edge.
    pub y: i32,
    /// Width.
    pub width: i32,
    /// Height.
    pub height: i32,
}

/// Edges of a rectangle that lies within its picture.
#[derive(Clone, Copy)]
struct Part {
    left: u32,
    top: u32,
    right: u32,
    bottom: u32,
}

impl Part {
    fn of(rect: Rect, width: u32, height: u32) -> Self {
        let within = |it: i32, end: u32| u32::try_from(it).unwrap_or(0).min(end);
        let left = within(rect.x, width);
        let top = within(rect.y, height);
        Self {
            left,
            top,
            right: within(rect.x.saturating_add(rect.width), width).max(left),
            bottom: within(rect.y.saturating_add(rect.height), height).max(top),
        }
    }

    fn around(self, other: Self) -> Self {
        Self {
            left: self.left.min(other.left),
            top: self.top.min(other.top),
            right: self.right.max(other.right),
            bottom: self.bottom.max(other.bottom),
        }
    }
}

/// The helper's side.
pub struct Writer {
    memory: Memory,
    own: usize,
    made: u64,
    size: (u32, u32),
    /// What of each slot is older than the picture: the parts that changed since it was written.
    changed: [Vec<Part>; 3],
}

impl Writer {
    /// Writes into `memory`, which a [`Reader`] has made ready.
    pub fn new(memory: Memory) -> Self {
        Self {
            memory,
            own: 2,
            made: 0,
            size: (0, 0),
            changed: Default::default(),
        }
    }

    /// Gives the client the picture `bgra`, as RGBA, of which `changed` differs from the last one.
    /// Only what differs from what the slot holds is copied. `false`: a picture of this size has no
    /// place, and nothing was done.
    pub fn publish(&mut self, bgra: &[u8], width: u32, height: u32, changed: &[Rect]) -> bool {
        if self.memory.bytes(width, height) != Some(bgra.len()) {
            return false;
        }
        let whole = Part {
            left: 0,
            top: 0,
            right: width,
            bottom: height,
        };
        let is_resized = std::mem::replace(&mut self.size, (width, height)) != (width, height);
        for parts in &mut self.changed {
            if is_resized {
                *parts = vec![whole];
                continue;
            }
            parts.extend(changed.iter().map(|it| Part::of(*it, width, height)));
            if parts.len() > MOST_PARTS {
                let around = parts.iter().copied().reduce(Part::around);
                parts.clear();
                parts.extend(around);
            }
        }
        // SAFETY: the slot is ours until it is swapped away below, and long enough for this size. A
        // client that keeps to the protocol does not read it meanwhile.
        let slot =
            unsafe { std::slice::from_raw_parts_mut(self.memory.slot(self.own), bgra.len()) };
        for part in self.changed[self.own].drain(..) {
            for row in part.top..part.bottom {
                let start = (row as usize * width as usize + part.left as usize) * 4;
                let end = start + (part.right - part.left) as usize * 4;
                swap_red_and_blue(&bgra[start..end], &mut slot[start..end]);
            }
        }
        self.made += 1;
        let header = self.memory.header();
        let size = &header.sizes[self.own];
        size.width.store(width, Ordering::Relaxed);
        size.height.store(height, Ordering::Relaxed);
        size.generation.store(self.made, Ordering::Relaxed);
        let before = header.middle.swap(self.own as u32 | NEW, Ordering::AcqRel);
        self.own = (before & 3) as usize % 3;
        true
    }
}

fn swap_red_and_blue(from: &[u8], to: &mut [u8]) {
    for (to, &[blue, green, red, alpha]) in to.as_chunks_mut().0.iter_mut().zip(from.as_chunks().0)
    {
        *to = [red, green, blue, alpha];
    }
}

/// The client's side.
pub struct Reader {
    memory: Memory,
    own: usize,
}

/// One picture, RGBA with premultiplied alpha, row after row. It stays as it is until the reader is
/// asked for the next one.
pub struct Picture<'a> {
    /// Pixels in a row.
    pub width: u32,
    /// Rows.
    pub height: u32,
    /// Grows with every picture of one helper, so the same one is not uploaded twice.
    pub generation: u64,
    rgba: *const u8,
    held: PhantomData<&'a Reader>,
}

impl Picture<'_> {
    /// The first byte. It is in memory that another process has too, so no slice of it is handed out.
    pub fn as_ptr(&self) -> *const u8 {
        self.rgba
    }

    /// The bytes: four for each pixel.
    pub fn len(&self) -> usize {
        self.width as usize * self.height as usize * 4
    }

    /// Never: a picture has pixels.
    pub fn is_empty(&self) -> bool {
        false
    }

    /// Puts the bytes into `to`, in place of what it holds.
    pub fn copy_to(&self, to: &mut Vec<u8>) {
        to.clear();
        to.reserve(self.len());
        // SAFETY: the picture has this many bytes, which the reader keeps mapped, and `to` has room.
        unsafe {
            std::ptr::copy_nonoverlapping(self.rgba, to.as_mut_ptr(), self.len());
            to.set_len(self.len());
        }
    }
}

impl Reader {
    /// Reads from `memory`, which is new: all zero.
    pub fn new(memory: Memory) -> Self {
        memory.header().middle.store(1, Ordering::Release);
        Self { memory, own: 0 }
    }

    /// The newest picture, `None` while there was none. It takes a look and at most one swap, so it
    /// is work for the thread that presents.
    pub fn latest(&mut self) -> Option<Picture<'_>> {
        let header = self.memory.header();
        if header.middle.load(Ordering::Acquire) & NEW != 0 {
            let before = header.middle.swap(self.own as u32, Ordering::AcqRel);
            let taken = (before & 3) as usize;
            if taken < 3 {
                self.own = taken;
            }
        }
        let size = &header.sizes[self.own];
        let width = size.width.load(Ordering::Relaxed);
        let height = size.height.load(Ordering::Relaxed);
        let generation = size.generation.load(Ordering::Relaxed);
        self.memory.bytes(width, height)?;
        (generation > 0).then(|| Picture {
            width,
            height,
            generation,
            rgba: self.memory.slot(self.own),
            held: PhantomData,
        })
    }
}

#[cfg(target_os = "linux")]
pub use mapped::{create, open, receive, send};

/// The memory as a file without a name, and how it travels over the socket to the helper.
#[cfg(target_os = "linux")]
mod mapped {
    use std::ffi::c_void;
    use std::io::{self, IoSlice, IoSliceMut};
    use std::mem::MaybeUninit;
    use std::os::fd::{AsFd as _, BorrowedFd, OwnedFd};
    use std::os::unix::net::UnixStream;
    use std::ptr::NonNull;

    use rustix::fs::{MemfdFlags, SealFlags, fcntl_add_seals, fstat, ftruncate, memfd_create};
    use rustix::mm::{MapFlags, ProtFlags, mmap, munmap};
    use rustix::net::{
        RecvAncillaryBuffer, RecvAncillaryMessage, RecvFlags, SendAncillaryBuffer,
        SendAncillaryMessage, SendFlags, recvmsg, sendmsg,
    };

    use super::{MAX_PIXELS, Memory, length};

    /// Memory for pictures of the largest size, and the file it is. Its pages are taken only when
    /// they are written, and nobody can make it shorter, so reading it never faults.
    pub fn create() -> io::Result<(OwnedFd, Memory)> {
        let flags = MemfdFlags::CLOEXEC | MemfdFlags::ALLOW_SEALING;
        let file = memfd_create(c"sixm-ui-pictures", flags)?;
        ftruncate(&file, length(MAX_PIXELS) as u64)?;
        fcntl_add_seals(&file, SealFlags::SHRINK | SealFlags::GROW | SealFlags::SEAL)?;
        let memory = open(file.as_fd())?;
        Ok((file, memory))
    }

    /// Maps what [`create`] made.
    pub fn open(file: BorrowedFd<'_>) -> io::Result<Memory> {
        let size = length(MAX_PIXELS);
        if u64::try_from(fstat(file)?.st_size) != Ok(size as u64) {
            return Err(io::Error::other(
                "the memory for the pictures has another size",
            ));
        }
        let prot = ProtFlags::READ | ProtFlags::WRITE;
        // SAFETY: a new mapping, where the system chooses, of a file of this length.
        let start = unsafe { mmap(std::ptr::null_mut(), size, prot, MapFlags::SHARED, file, 0) }?;
        let start = NonNull::new(start.cast()).ok_or_else(|| io::Error::other("mapped at 0"))?;
        let owner = Box::new(Mapping(start, size));
        // SAFETY: a mapping is aligned to a page and lives until its owner unmaps it.
        Ok(unsafe { Memory::new(start, MAX_PIXELS, owner) })
    }

    struct Mapping(NonNull<u8>, usize);

    // SAFETY: a mapping belongs to the process, not to a thread.
    unsafe impl Send for Mapping {}

    impl Drop for Mapping {
        fn drop(&mut self) {
            // SAFETY: the mapping that was made, unmapped once, when nothing reads it any more.
            let _ = unsafe { munmap(self.0.as_ptr().cast::<c_void>(), self.1) };
        }
    }

    /// Writes `bytes` to `socket`, with the file of the memory beside them. As with a write, not all
    /// of them may go.
    pub fn send(socket: &UnixStream, bytes: &[u8], file: BorrowedFd<'_>) -> io::Result<usize> {
        let files = [file];
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut beside = SendAncillaryBuffer::new(&mut space);
        beside.push(SendAncillaryMessage::ScmRights(&files));
        let bytes = [IoSlice::new(bytes)];
        Ok(sendmsg(socket, &bytes, &mut beside, SendFlags::NOSIGNAL)?)
    }

    /// Reads from `socket` into `bytes`, and takes the file that came with them.
    pub fn receive(socket: &UnixStream, bytes: &mut [u8]) -> io::Result<(usize, Option<OwnedFd>)> {
        let mut space = [MaybeUninit::uninit(); rustix::cmsg_space!(ScmRights(1))];
        let mut beside = RecvAncillaryBuffer::new(&mut space);
        let mut bytes = [IoSliceMut::new(bytes)];
        let got = recvmsg(socket, &mut bytes, &mut beside, RecvFlags::CMSG_CLOEXEC)?;
        let file = beside.drain().find_map(|it| match it {
            RecvAncillaryMessage::ScmRights(mut files) => files.next(),
            _ => None,
        });
        Ok((got.bytes, file))
    }
}

#[cfg(test)]
mod tests {
    use std::ptr::NonNull;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

    use super::{MAX_SIDE, Memory, NEW, Reader, Rect, Writer, length};

    /// Two sides of one memory, without a system's help.
    fn sides(max_pixels: u32) -> (Writer, Reader) {
        let words: Arc<Vec<AtomicU64>> = Arc::new(
            (0..length(max_pixels) / 8)
                .map(|_| AtomicU64::new(0))
                .collect(),
        );
        let start = NonNull::new(words.as_ptr().cast_mut().cast::<u8>()).unwrap();
        // SAFETY: aligned to 8, long enough, and kept by the owner that goes along.
        let memory = || unsafe { Memory::new(start, max_pixels, Box::new(words.clone())) };
        let reader = Reader::new(memory());
        (Writer::new(memory()), reader)
    }

    const fn rect(x: i32, y: i32, width: i32, height: i32) -> Rect {
        Rect {
            x,
            y,
            width,
            height,
        }
    }

    fn read(reader: &mut Reader) -> Option<(u32, u32, u64, Vec<u8>)> {
        let picture = reader.latest()?;
        let mut bytes = Vec::new();
        picture.copy_to(&mut bytes);
        Some((picture.width, picture.height, picture.generation, bytes))
    }

    fn swapped(bgra: &[u8]) -> Vec<u8> {
        let pixels = bgra.as_chunks::<4>().0.iter();
        pixels.flat_map(|it| [it[2], it[1], it[0], it[3]]).collect()
    }

    #[test]
    fn a_picture_arrives_as_rgba_and_only_what_changed_is_copied() {
        let (mut writer, mut reader) = sides(16);
        assert!(read(&mut reader).is_none());
        let mut frame: Vec<u8> = (0..64).collect();
        // Until every slot has the picture.
        for generation in 1..=4 {
            assert!(writer.publish(&frame, 4, 4, &[]));
            let (width, height, made, bytes) = read(&mut reader).unwrap();
            assert_eq!((width, height, made), (4, 4, generation));
            assert_eq!(bytes, swapped(&frame));
        }
        // Two pixels change, and one of them is reported: only that one is copied.
        let before = swapped(&frame);
        frame[0] = 200;
        frame[60] = 200;
        assert!(writer.publish(&frame, 4, 4, &[rect(0, 0, 1, 1)]));
        let (.., bytes) = read(&mut reader).unwrap();
        assert_eq!(bytes[..4], swapped(&frame)[..4]);
        assert_eq!(bytes[4..], before[4..]);
    }

    #[test]
    fn a_reader_that_lags_still_gets_every_change() {
        let (mut writer, mut reader) = sides(64 * 64);
        let mut frame = vec![0u8; 64 * 48 * 4];
        let mut seed = 7u64;
        let mut roll = |below: u64| {
            seed = seed.wrapping_mul(6_364_136_223_846_793_005).wrapping_add(1);
            (seed >> 33) % below
        };
        for step in 0..2_000u64 {
            let mut parts = Vec::new();
            // More parts than are kept apart, now and then.
            for _ in 0..=roll(12) {
                let (x, y) = (roll(64), roll(48));
                let (width, height) = (1 + roll(8), 1 + roll(8));
                for row in y..(y + height).min(48) {
                    for column in x..(x + width).min(64) {
                        frame[(row * 64 + column) as usize * 4] = step as u8;
                    }
                }
                parts.push(rect(x as i32, y as i32, width as i32, height as i32));
            }
            assert!(writer.publish(&frame, 64, 48, &parts));
            if roll(3) == 0 {
                let (.., made, bytes) = read(&mut reader).unwrap();
                assert_eq!(made, step + 1);
                assert_eq!(bytes, swapped(&frame), "step {step}");
            }
        }
    }

    #[test]
    fn another_size_is_a_whole_picture_and_one_without_a_place_is_none() {
        let (mut writer, mut reader) = sides(16);
        assert!(writer.publish(&[1; 64], 4, 4, &[]));
        assert!(writer.publish(&[2; 32], 4, 2, &[]));
        assert_eq!(read(&mut reader).unwrap().3, vec![2; 32]);
        // Back to the first size: nothing of the old picture of that size stays.
        assert!(writer.publish(&[3; 64], 4, 4, &[]));
        assert_eq!(read(&mut reader).unwrap().3, vec![3; 64]);
        for (bytes, width, height) in [
            (68, 17, 1),
            (0, 0, 4),
            (32, 4, 4),
            (((MAX_SIDE + 1) * 4) as usize, MAX_SIDE + 1, 1),
        ] {
            assert!(!writer.publish(&vec![9; bytes], width, height, &[]));
        }
        assert_eq!(read(&mut reader).unwrap().3, vec![3; 64]);
        // Parts outside the picture are cut to it.
        assert!(writer.publish(&[3; 64], 4, 4, &[rect(-5, 9, i32::MAX, i32::MAX)]));
    }

    #[test]
    fn numbers_of_a_helper_are_checked() {
        let (mut writer, mut reader) = sides(16);
        assert!(writer.publish(&[1; 64], 4, 4, &[]));
        assert!(read(&mut reader).is_some());
        for (width, height) in [(5, 4), (0, 4), (u32::MAX, u32::MAX)] {
            let own = reader.own;
            let size = &reader.memory.header().sizes[own];
            size.width.store(width, Ordering::Relaxed);
            size.height.store(height, Ordering::Relaxed);
            assert!(read(&mut reader).is_none(), "{width}x{height}");
        }
        let own = reader.own;
        reader
            .memory
            .header()
            .middle
            .store(3 | NEW, Ordering::Release);
        let _ = reader.latest();
        assert_eq!(reader.own, own);
    }

    #[test]
    fn no_picture_is_ever_half_written_or_older_than_the_last() {
        const SIDE: u32 = 128;
        let (mut writer, mut reader) = sides(SIDE * SIDE);
        let is_over = Arc::new(AtomicBool::new(false));
        let stop = is_over.clone();
        let writing = std::thread::spawn(move || {
            let mut frame = vec![0u8; (SIDE * SIDE * 4) as usize];
            for step in 0u32.. {
                if stop.load(Ordering::Relaxed) {
                    break;
                }
                frame.fill(step as u8);
                writer.publish(&frame, SIDE, SIDE, &[rect(0, 0, SIDE as i32, SIDE as i32)]);
            }
        });
        let mut last = 0;
        let mut seen = 0;
        while seen < 2_000 {
            let Some((.., generation, bytes)) = read(&mut reader) else {
                continue;
            };
            assert!(generation >= last, "{generation} after {last}");
            seen += u32::from(generation != last);
            last = generation;
            let expected = (generation - 1) as u8;
            assert!(bytes.iter().all(|it| *it == expected), "torn");
        }
        is_over.store(true, Ordering::Relaxed);
        writing.join().unwrap();
    }
}
