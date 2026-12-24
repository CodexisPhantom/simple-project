//! The position-log ring writer (observability.md §2.4, §6.2).
//!
//! [`PositionLogWriter`] owns a bounded ring of 1024 encoded records and a
//! writer thread behind it. [`PositionLogWriter::sample`], `event` and `clock`
//! only encode into a stack array and push without waiting; a full ring, a
//! stopped writer or a closed channel drops and counts the record instead of
//! blocking the caller. [`PositionLogWriter::create`] writes the 128-byte
//! header before returning, and [`PositionLogWriter::finish`] drains the ring
//! and joins the thread. If records were lost, the header says how many.

use std::fs::{self, File};
use std::io::{self, Seek, SeekFrom, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::mpsc::{self, SyncSender};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};

use crate::error::{Error, Result};

use super::format::{self, RECORD_SIZE, RecordBytes};
use super::{ClockSample, EventSample, PositionLogHeader, Sample};

/// Depth of the position-record ring (observability.md §2.4).
pub const RING_CAPACITY: usize = 1024;

/// Counters for one position log writer.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PositionLogStats {
    /// Records accepted by the writer thread and written to the file.
    pub written: u64,
    /// Records dropped because the ring was full, closed or stopped.
    pub dropped: u64,
    /// Records in the ring that the writer thread has not written yet.
    pub waiting: u64,
    /// Header plus record bytes written to the file.
    pub bytes: u64,
    /// Failed writes; after the first failure the writer thread stops.
    pub write_errors: u64,
}

#[derive(Default)]
struct WriterShared {
    pushed: AtomicU64,
    written: AtomicU64,
    dropped: AtomicU64,
    bytes: AtomicU64,
    write_errors: AtomicU64,
    error: Mutex<Option<String>>,
}

impl WriterShared {
    fn snapshot(&self) -> PositionLogStats {
        let written = self.written.load(Ordering::Relaxed);
        let dropped = self.dropped.load(Ordering::Relaxed);
        let pushed = self.pushed.load(Ordering::Relaxed);
        PositionLogStats {
            written,
            dropped,
            waiting: pushed.saturating_sub(written + dropped),
            bytes: self.bytes.load(Ordering::Relaxed),
            write_errors: self.write_errors.load(Ordering::Relaxed),
        }
    }

    fn record_error(&self, message: String) {
        self.write_errors.fetch_add(1, Ordering::Relaxed);
        let mut slot = self
            .error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner());
        if slot.is_none() {
            *slot = Some(message);
        }
    }
}

/// Writes position-log records from a bounded non-blocking ring.
pub struct PositionLogWriter {
    sender: Option<SyncSender<RecordBytes>>,
    handle: Option<JoinHandle<()>>,
    shared: Arc<WriterShared>,
    /// The file, to say in its header what is missing.
    file: Option<File>,
}

impl PositionLogWriter {
    /// Creates `path` (and its parent directories), writes `header`, and
    /// starts the writer thread.
    pub fn create(path: &Path, header: PositionLogHeader) -> Result<Self> {
        if let Some(parent) = path.parent()
            && !parent.as_os_str().is_empty()
        {
            fs::create_dir_all(parent)?;
        }
        let file = File::create(path)?;
        let second = file.try_clone()?;
        let mut writer = Self::start_with_sink(Box::new(file), &header, RING_CAPACITY)?;
        writer.file = Some(second);
        Ok(writer)
    }

    fn start_with_sink(
        mut sink: Box<dyn Write + Send>,
        header: &PositionLogHeader,
        capacity: usize,
    ) -> Result<Self> {
        let shared = Arc::new(WriterShared::default());
        let header_bytes = format::encode_header(header);
        sink.write_all(&header_bytes)?;
        shared
            .bytes
            .fetch_add(header_bytes.len() as u64, Ordering::Relaxed);

        let (sender, receiver) = mpsc::sync_channel::<RecordBytes>(capacity.max(1));
        let thread_shared = Arc::clone(&shared);
        let handle = thread::Builder::new()
            .name("sixm-position-log".to_owned())
            .spawn(move || {
                let mut sink = sink;
                while let Ok(record) = receiver.recv() {
                    match sink.write_all(&record) {
                        Ok(()) => {
                            thread_shared.written.fetch_add(1, Ordering::Relaxed);
                            thread_shared
                                .bytes
                                .fetch_add(RECORD_SIZE as u64, Ordering::Relaxed);
                        }
                        Err(error) => {
                            thread_shared.record_error(error.to_string());
                            break;
                        }
                    }
                }
            })
            .map_err(|error| Error::Io(io::Error::other(error.to_string())))?;

        Ok(Self {
            sender: Some(sender),
            handle: Some(handle),
            shared,
            file: None,
        })
    }

    /// Enqueue one `SAMPLE` record without blocking. Returns nothing; a drop
    /// is counted in [`PositionLogStats::dropped`].
    pub fn sample(&self, sample: &Sample) {
        self.push(format::encode_sample(sample));
    }

    /// Enqueue one `EVENT` record without blocking.
    pub fn event(&self, event: &EventSample) {
        self.push(format::encode_event(event));
    }

    /// Enqueue one `CLOCK` record without blocking.
    pub fn clock(&self, clock: &ClockSample) {
        self.push(format::encode_clock(clock));
    }

    /// The records dropped so far.
    pub fn dropped(&self) -> u64 {
        self.shared.dropped.load(Ordering::Relaxed)
    }

    /// A snapshot of the writer counters while it is still running.
    pub fn stats(&self) -> PositionLogStats {
        self.shared.snapshot()
    }

    /// Drain the ring, join the writer thread and report the counters.
    ///
    /// Returns [`Error::Io`] when the writer thread hit a write failure or
    /// panicked; records already written stay in the file.
    pub fn finish(mut self) -> Result<PositionLogStats> {
        self.shutdown();
        let error = self
            .shared
            .error
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take();
        if let Some(message) = error {
            return Err(Error::Io(io::Error::other(format!(
                "position log writer failed: {message}"
            ))));
        }
        Ok(self.shared.snapshot())
    }

    fn push(&self, record: RecordBytes) {
        self.shared.pushed.fetch_add(1, Ordering::Relaxed);
        let dropped = match &self.sender {
            Some(sender) => match sender.try_send(record) {
                Ok(()) => false,
                Err(mpsc::TrySendError::Full(_)) | Err(mpsc::TrySendError::Disconnected(_)) => true,
            },
            None => true,
        };
        if dropped {
            self.shared.dropped.fetch_add(1, Ordering::Relaxed);
        }
    }

    fn shutdown(&mut self) {
        if let Some(sender) = self.sender.take() {
            drop(sender);
        }
        if let Some(handle) = self.handle.take()
            && handle.join().is_err()
        {
            self.shared
                .record_error("writer thread panicked".to_owned());
        }
        let stats = self.shared.snapshot();
        let lost = u32::try_from(stats.dropped + stats.write_errors).unwrap_or(u32::MAX);
        if let Some(mut file) = self.file.take()
            && lost > 0
        {
            // On a full disk too: these bytes are in the file already.
            let marked = file
                .seek(SeekFrom::Start(format::LOST_OFFSET as u64))
                .and_then(|_| file.write_all(&lost.to_le_bytes()));
            if let Err(error) = marked {
                self.shared.record_error(error.to_string());
            }
        }
    }
}

impl Drop for PositionLogWriter {
    fn drop(&mut self) {
        self.shutdown();
    }
}

#[cfg(test)]
mod tests {
    use std::io::{self, Write};
    use std::sync::{Arc, Condvar, Mutex};
    use std::time::{Duration, Instant};

    use super::PositionLogWriter;
    use crate::position_log::{
        PeerId, PositionLogHeader, Sample, SampleFlags, SampleRole, SessionId,
    };

    struct BlockingSink {
        gate: Arc<(Mutex<bool>, Condvar)>,
        wrote_header: bool,
    }

    impl Write for BlockingSink {
        fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
            if self.wrote_header {
                let (lock, ready) = &*self.gate;
                let mut released = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
                while !*released {
                    released = ready
                        .wait(released)
                        .unwrap_or_else(|poisoned| poisoned.into_inner());
                }
            } else {
                self.wrote_header = true;
            }
            Ok(buf.len())
        }

        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }

    fn header() -> PositionLogHeader {
        PositionLogHeader {
            role: SampleRole::Owner,
            protocol_version: 1,
            tick_rate_hz: 30,
            game_build: None,
            first_tick: 0,
            session: SessionId(1),
            peer: PeerId(1),
            start_unix_ms: 0,
            label: "stalled".to_owned(),
        }
    }

    fn sample(tick: u32) -> Sample {
        Sample {
            tick,
            entity_index: 1,
            entity_generation: 1,
            flags: SampleFlags::OWNER_IS_SELF,
            seat: 255,
            position: [0.0, 0.0, 0.0],
            heading_rad: 0.0,
            speed_mps: 0.0,
        }
    }

    #[test]
    fn stalled_writer_drops_records_and_keeps_caller_responsive() {
        let gate = Arc::new((Mutex::new(false), Condvar::new()));
        let sink = BlockingSink {
            gate: Arc::clone(&gate),
            wrote_header: false,
        };
        let writer = PositionLogWriter::start_with_sink(Box::new(sink), &header(), 8)
            .expect("start writer with blocking sink");

        let started = Instant::now();
        for tick in 0..2_000 {
            writer.sample(&sample(tick));
        }
        let elapsed = started.elapsed();

        assert!(
            elapsed < Duration::from_secs(1),
            "caller blocked for {elapsed:?} on a stalled writer"
        );
        assert!(writer.dropped() > 0, "a stalled writer must drop records");
        // The ring, and the one the thread took out of it, if it did.
        assert!((8..=9).contains(&writer.stats().waiting));

        {
            let (lock, ready) = &*gate;
            *lock.lock().unwrap_or_else(|p| p.into_inner()) = true;
            ready.notify_all();
        }
        let stats = writer.finish().expect("finish after releasing sink");
        assert_eq!(stats.dropped + stats.written, 2_000);
        assert_eq!(stats.waiting, 0);
        assert_eq!(stats.write_errors, 0);
    }
}
