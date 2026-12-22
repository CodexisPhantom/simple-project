//! Fixed-stride reader for position logs (observability.md §6.2).
//!
//! The file is read once and walked at a fixed 32-byte stride after the
//! 128-byte header. Validation happens before any record is handed out and
//! every failure names the byte offset of the offending field, record or
//! truncated tail; a short or malformed file never panics.

use std::fs;
use std::path::Path;

use crate::error::{Error, Result};

use super::format::{self, HEADER_SIZE, RECORD_SIZE};
use super::{ClockSample, EventSample, PositionLogHeader, Record, Sample};

/// Reads and validates a position log from `path`.
pub fn read_position_log(path: &Path) -> Result<PositionLogReader> {
    let bytes = fs::read(path)?;
    PositionLogReader::from_bytes(&bytes)
}

/// A validated position log held in memory: its header and decoded records.
#[derive(Clone, Debug, PartialEq)]
pub struct PositionLogReader {
    header: PositionLogHeader,
    lost: u32,
    records: Vec<Record>,
}

impl PositionLogReader {
    /// Parses and validates a complete position log from `bytes`.
    pub fn from_bytes(bytes: &[u8]) -> Result<Self> {
        let header = format::decode_header(bytes)?;
        let lost = bytes.first_chunk().map_or(0, format::decode_lost);
        let mut records = Vec::new();
        let mut offset = HEADER_SIZE;
        while offset < bytes.len() {
            let remaining = bytes.len() - offset;
            if remaining < RECORD_SIZE {
                return Err(Error::Truncated {
                    offset: offset as u64,
                    expected: RECORD_SIZE,
                    found: remaining,
                });
            }
            let record =
                format::decode_record(&bytes[offset..offset + RECORD_SIZE], offset as u64)?;
            records.push(record);
            offset += RECORD_SIZE;
        }
        Ok(Self {
            header,
            lost,
            records,
        })
    }

    /// The validated header.
    pub fn header(&self) -> &PositionLogHeader {
        &self.header
    }

    /// Records the writer could not write. A log without them proves nothing about their ticks.
    pub fn lost(&self) -> u32 {
        self.lost
    }

    /// Every decoded record in file order.
    pub fn records(&self) -> &[Record] {
        &self.records
    }

    /// The number of records in the log.
    pub fn len(&self) -> usize {
        self.records.len()
    }

    /// Whether the log has no records.
    pub fn is_empty(&self) -> bool {
        self.records.is_empty()
    }

    /// Drops the `SAMPLE` records that `keep` refuses; events and clocks stay.
    ///
    /// An observer logs the entities of every owner, and [`super::compare()`] takes one owner.
    pub fn retain_samples(&mut self, mut keep: impl FnMut(&Sample) -> bool) {
        self.records.retain(|record| match record {
            Record::Sample(sample) => keep(sample),
            Record::Event(_) | Record::Clock(_) => true,
        });
    }

    /// Every `SAMPLE` record in file order.
    pub fn samples(&self) -> impl Iterator<Item = &Sample> {
        self.records.iter().filter_map(|record| match record {
            Record::Sample(sample) => Some(sample),
            _ => None,
        })
    }

    /// Every `EVENT` record in file order.
    pub fn events(&self) -> impl Iterator<Item = &EventSample> {
        self.records.iter().filter_map(|record| match record {
            Record::Event(event) => Some(event),
            _ => None,
        })
    }

    /// Every `CLOCK` record in file order.
    pub fn clocks(&self) -> impl Iterator<Item = &ClockSample> {
        self.records.iter().filter_map(|record| match record {
            Record::Clock(clock) => Some(clock),
            _ => None,
        })
    }
}
