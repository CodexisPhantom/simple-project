//! Reads a recording back, one frame at a time.

use std::fs::File;
use std::io::{self, BufReader, Read};
use std::path::Path;

use super::RecordError;
use super::format::{
    FRAME_HEADER_BYTES, FrameHeader, HEADER_BYTES, MAX_PAYLOAD, RecordHeader, RecordKind,
};

/// One recorded frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Frame<'a> {
    /// What the payload is.
    pub kind: RecordKind,
    /// The tick the frame belongs to.
    pub tick: u32,
    /// Microseconds since the recording started.
    pub time_us: u64,
    /// The bytes, as the transport saw them.
    pub payload: &'a [u8],
}

/// A validated recording.
///
/// Whether a file with [`Flags`](super::Flags) set is good enough is the caller's decision: a
/// regression replay refuses it, a load test does not.
pub struct RecordReader<R> {
    source: R,
    header: RecordHeader,
    offset: u64,
    payload: [u8; MAX_PAYLOAD],
}

impl RecordReader<BufReader<File>> {
    /// Opens a file and validates its header.
    pub fn open(path: &Path) -> Result<Self, RecordError> {
        Self::new(BufReader::new(File::open(path)?))
    }
}

impl<R: Read> RecordReader<R> {
    /// Validates the header at the start of `source`.
    pub fn new(mut source: R) -> Result<Self, RecordError> {
        let mut bytes = [0u8; HEADER_BYTES];
        let len = fill(&mut source, &mut bytes)?;
        Ok(Self {
            header: RecordHeader::decode(&bytes, len)?,
            source,
            offset: HEADER_BYTES as u64,
            payload: [0; MAX_PAYLOAD],
        })
    }

    /// The file header.
    pub fn header(&self) -> &RecordHeader {
        &self.header
    }

    /// Where the next frame starts in the file.
    pub(super) fn offset(&self) -> u64 {
        self.offset
    }

    /// The next frame, or `None` at the end of the file. The offset in an error is the file's.
    pub fn next_frame(&mut self) -> Result<Option<Frame<'_>>, RecordError> {
        let start = self.offset;
        let mut bytes = [0u8; FRAME_HEADER_BYTES];
        match fill(&mut self.source, &mut bytes)? {
            0 => return Ok(None),
            FRAME_HEADER_BYTES => {}
            _ => return Err(RecordError::Truncated { offset: start }),
        }
        let frame = FrameHeader::decode(&bytes, start)?;
        let payload = &mut self.payload[..usize::from(frame.len)];
        if fill(&mut self.source, payload)? < payload.len() {
            return Err(RecordError::Truncated { offset: start });
        }
        self.offset = start + (FRAME_HEADER_BYTES + payload.len()) as u64;
        Ok(Some(Frame {
            kind: frame.kind,
            tick: frame.tick,
            time_us: frame.time_us,
            payload,
        }))
    }
}

/// Reads until `out` is full or the source ends, and returns how much was read.
fn fill(source: &mut impl Read, out: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < out.len() {
        match source.read(&mut out[filled..]) {
            Ok(0) => break,
            Ok(read) => filled += read,
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(error),
        }
    }
    Ok(filled)
}
