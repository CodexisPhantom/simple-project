//! Reliable length-prefixed stream channel.
//!
//! One message is a 4-byte big-endian payload length followed by that many
//! payload bytes. The reliable stream owns the length prefix; the control
//! message encoder in `sixm-proto` owns the payload bytes.

use std::io;
use std::pin::Pin;

use sixm_proto::limits::MAX_CONTROL_FRAME;
use sixm_proto::{ControlMessage, encode_control};
use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use crate::record::{ConnectionRecorder, RecordKind};
use crate::{NetError, Result};

/// Width of the big-endian length prefix in bytes.
pub const LENGTH_PREFIX_BYTES: usize = 4;

pub(crate) type BoxReader = Box<dyn AsyncRead + Send + Unpin>;
pub(crate) type BoxWriter = Box<dyn AsyncWrite + Send + Unpin>;

/// A reliable bidirectional stream with length-prefixed framing.
pub struct Stream {
    reader: StreamReader,
    writer: StreamWriter,
}

/// The receiving half of a [`Stream`].
pub struct StreamReader {
    reader: BoxReader,
    max_frame: usize,
    pending_len: Option<usize>,
    recorder: Option<ConnectionRecorder>,
}

/// The sending half of a [`Stream`].
pub struct StreamWriter {
    writer: BoxWriter,
    /// Frames that wait for [`write_gathered`](Self::write_gathered).
    gathered: Vec<u8>,
    max_frame: usize,
    recorder: Option<ConnectionRecorder>,
}

impl Stream {
    /// Wraps a reader and writer with the control-frame maximum
    /// ([`MAX_CONTROL_FRAME`]).
    pub fn new(reader: BoxReader, writer: BoxWriter) -> Self {
        Self::with_max_frame(reader, writer, MAX_CONTROL_FRAME)
    }

    /// Wraps a reader and writer with a custom maximum frame payload.
    pub fn with_max_frame(reader: BoxReader, writer: BoxWriter, max_frame: usize) -> Self {
        Self {
            reader: StreamReader {
                reader,
                max_frame,
                pending_len: None,
                recorder: None,
            },
            writer: StreamWriter {
                writer,
                gathered: Vec::new(),
                max_frame,
                recorder: None,
            },
        }
    }

    /// Records every message of the stream from now on.
    pub(crate) fn recorded(mut self, recorder: Option<ConnectionRecorder>) -> Self {
        self.reader.recorder.clone_from(&recorder);
        self.writer.recorder = recorder;
        self
    }

    /// Records nothing of the stream, for one that carries files: they are on the disk anyway, and
    /// a recording has a size limit.
    pub fn unrecorded(mut self) -> Self {
        self.reader.recorder = None;
        self.writer.recorder = None;
        self
    }

    /// Puts something between the framing and the bytes, on a stream not used yet.
    pub(crate) fn map_io(
        mut self,
        map: impl FnOnce(BoxReader, BoxWriter) -> (BoxReader, BoxWriter),
    ) -> Self {
        (self.reader.reader, self.writer.writer) = map(self.reader.reader, self.writer.writer);
        self
    }

    /// The two directions, for a caller that reads and writes at the same time: neither can be
    /// cancelled to let the other go first.
    pub fn split(self) -> (StreamReader, StreamWriter) {
        (self.reader, self.writer)
    }

    /// Maximum payload length accepted by [`read_frame`](Self::read_frame) and
    /// [`write_frame`](Self::write_frame).
    pub fn max_frame(&self) -> usize {
        self.reader.max_frame
    }

    /// See [`StreamWriter::write_frame`].
    pub async fn write_frame(&mut self, payload: &[u8]) -> Result<()> {
        self.writer.write_frame(payload).await
    }

    /// See [`StreamWriter::write_control`].
    pub async fn write_control(&mut self, message: &ControlMessage) -> Result<()> {
        self.writer.write_control(message).await
    }

    /// See [`StreamWriter::finish`].
    pub async fn finish(&mut self) -> Result<()> {
        self.writer.finish().await
    }

    /// See [`StreamReader::read_frame`].
    pub async fn read_frame(&mut self, out: &mut [u8]) -> Result<usize> {
        self.reader.read_frame(out).await
    }
}

impl StreamWriter {
    /// Frames and writes one message.
    ///
    /// # Cancel safety
    ///
    /// This method is not cancellation safe. Dropping the returned future can
    /// leave a partial length prefix or payload on the stream, so later frames
    /// cannot be parsed reliably.
    pub async fn write_frame(&mut self, payload: &[u8]) -> Result<()> {
        let len = self.frame_len(payload)?;
        write_all_bytes(&mut self.writer, &len).await?;
        if !payload.is_empty() {
            write_all_bytes(&mut self.writer, payload).await?;
        }
        if let Some(recorder) = &self.recorder {
            recorder.record(RecordKind::StreamOut, payload);
        }
        Ok(())
    }

    /// Frames `payload` into what [`write_gathered`](Self::write_gathered) writes next, so that all
    /// that waits goes out at once.
    pub fn gather(&mut self, payload: &[u8]) -> Result<()> {
        let len = self.frame_len(payload)?;
        self.gathered.extend_from_slice(&len);
        self.gathered.extend_from_slice(payload);
        Ok(())
    }

    /// Writes what was gathered, the same bytes as a [`write_frame`](Self::write_frame) for each.
    ///
    /// # Cancel safety
    ///
    /// Not cancellation safe, like [`write_frame`](Self::write_frame).
    pub async fn write_gathered(&mut self) -> Result<()> {
        // Its memory goes with it: a join says much more than any time after.
        let gathered = std::mem::take(&mut self.gathered);
        write_all_bytes(&mut self.writer, &gathered).await?;
        if let Some(recorder) = &self.recorder {
            let mut rest = gathered.as_slice();
            while let Some((len, after)) = rest.split_first_chunk::<LENGTH_PREFIX_BYTES>() {
                let (payload, next) = after.split_at(u32::from_be_bytes(*len) as usize);
                recorder.record(RecordKind::StreamOut, payload);
                rest = next;
            }
        }
        Ok(())
    }

    /// The length prefix of a frame.
    fn frame_len(&self, payload: &[u8]) -> Result<[u8; LENGTH_PREFIX_BYTES]> {
        let len = payload.len();
        match u32::try_from(len) {
            Ok(prefix) if len <= self.max_frame => Ok(prefix.to_be_bytes()),
            _ => Err(NetError::FrameTooLarge {
                len,
                max: self.max_frame,
            }),
        }
    }

    /// Encodes and writes one control message.
    ///
    /// # Cancel safety
    ///
    /// Not cancellation safe, like [`write_frame`](Self::write_frame).
    pub async fn write_control(&mut self, message: &ControlMessage) -> Result<()> {
        self.write_frame(&encode_control(message)?).await
    }

    /// Ends the sending side and waits until the peer has received everything written to it.
    pub async fn finish(&mut self) -> Result<()> {
        std::future::poll_fn(|cx| Pin::new(&mut self.writer).poll_shutdown(cx)).await?;
        Ok(())
    }
}

impl StreamReader {
    /// Reads one framed message into `out`, tolerating reads split at any byte
    /// boundary. An empty message yields `0` bytes.
    ///
    /// If `out` is too small, the length prefix is retained and the same frame
    /// can be read again with a larger buffer.
    ///
    /// # Cancel safety
    ///
    /// This method is not cancellation safe. Dropping the returned future
    /// after it has consumed part of the prefix or payload loses those bytes
    /// and desynchronises the stream. A [`NetError::BufferTooSmall`] error is
    /// recoverable: the prefix is kept in `pending_len` for a retry.
    pub async fn read_frame(&mut self, out: &mut [u8]) -> Result<usize> {
        let len = match self.pending_len {
            Some(len) => len,
            None => {
                let mut prefix = [0u8; LENGTH_PREFIX_BYTES];
                read_exact_bytes(&mut self.reader, &mut prefix).await?;
                let len = u32::from_be_bytes(prefix) as usize;
                if len > self.max_frame {
                    return Err(NetError::FrameTooLarge {
                        len,
                        max: self.max_frame,
                    });
                }
                len
            }
        };
        if len > out.len() {
            self.pending_len = Some(len);
            return Err(NetError::BufferTooSmall {
                needed: len,
                capacity: out.len(),
            });
        }
        self.pending_len = None;
        if len > 0 {
            read_exact_bytes(&mut self.reader, &mut out[..len]).await?;
        }
        if let Some(recorder) = &self.recorder {
            recorder.record(RecordKind::StreamIn, &out[..len]);
        }
        Ok(len)
    }
}

async fn read_exact_bytes(reader: &mut BoxReader, out: &mut [u8]) -> Result<()> {
    let mut filled = 0;
    while filled < out.len() {
        let mut buf = ReadBuf::new(&mut out[filled..]);
        let poll = std::future::poll_fn(|cx| {
            let reader = Pin::new(reader.as_mut());
            reader.poll_read(cx, &mut buf)
        })
        .await;
        match poll {
            Ok(()) => {
                let read = buf.filled().len();
                if read == 0 {
                    return Err(NetError::UnexpectedEof {
                        needed: out.len(),
                        got: filled,
                    });
                }
                filled += read;
            }
            Err(error) if error.kind() == io::ErrorKind::Interrupted => {}
            Err(error) => return Err(NetError::Io(error)),
        }
    }
    Ok(())
}

async fn write_all_bytes(writer: &mut BoxWriter, mut bytes: &[u8]) -> Result<()> {
    while !bytes.is_empty() {
        let written = std::future::poll_fn(|cx| {
            let writer = Pin::new(writer.as_mut());
            writer.poll_write(cx, bytes)
        })
        .await?;
        if written == 0 {
            return Err(NetError::Transport(
                "stream closed while writing".to_owned(),
            ));
        }
        bytes = &bytes[written..];
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::io;
    use std::pin::Pin;
    use std::sync::{Arc, Mutex};
    use std::task::{Context, Poll};

    use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

    use sixm_telemetry::SystemClock;

    use super::{LENGTH_PREFIX_BYTES, Stream};
    use crate::NetError;
    use crate::record::{
        CaptureRole, RecordConfig, RecordHeader, RecordKind, RecordReader, Recording,
    };

    struct ChunkReader {
        data: Vec<u8>,
        position: usize,
        max_chunk: usize,
    }

    impl AsyncRead for ChunkReader {
        fn poll_read(
            mut self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &mut ReadBuf<'_>,
        ) -> Poll<io::Result<()>> {
            if self.position >= self.data.len() {
                return Poll::Ready(Ok(()));
            }
            let remaining = self.data.len() - self.position;
            let take = remaining.min(self.max_chunk).min(buf.remaining());
            let end = self.position + take;
            buf.put_slice(&self.data[self.position..end]);
            self.position = end;
            Poll::Ready(Ok(()))
        }
    }

    struct NullWriter;

    impl AsyncWrite for NullWriter {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    #[derive(Clone)]
    struct VecWriter {
        data: Arc<Mutex<Vec<u8>>>,
    }

    impl AsyncWrite for VecWriter {
        fn poll_write(
            self: Pin<&mut Self>,
            _cx: &mut Context<'_>,
            buf: &[u8],
        ) -> Poll<io::Result<usize>> {
            self.data
                .lock()
                .expect("writer lock")
                .extend_from_slice(buf);
            Poll::Ready(Ok(buf.len()))
        }

        fn poll_flush(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }

        fn poll_shutdown(self: Pin<&mut Self>, _cx: &mut Context<'_>) -> Poll<io::Result<()>> {
            Poll::Ready(Ok(()))
        }
    }

    fn reader(data: Vec<u8>, max_chunk: usize) -> Box<dyn AsyncRead + Send + Unpin> {
        Box::new(ChunkReader {
            data,
            position: 0,
            max_chunk,
        })
    }

    fn null_writer() -> Box<dyn AsyncWrite + Send + Unpin> {
        Box::new(NullWriter)
    }

    #[tokio::test]
    async fn frames_messages_and_reassembles_split_reads_at_the_maximum() {
        const MAX: usize = 64;
        let max_message = vec![0xA5u8; MAX];
        let empty: &[u8] = &[];

        let captured = Arc::new(Mutex::new(Vec::new()));
        let mut writer = Stream::with_max_frame(
            reader(Vec::new(), 1),
            Box::new(VecWriter {
                data: Arc::clone(&captured),
            }),
            MAX,
        );
        writer.write_frame(empty).await.expect("write empty frame");
        writer
            .write_frame(&max_message)
            .await
            .expect("write max frame");

        let bytes = captured.lock().expect("captured bytes").clone();
        assert_eq!(bytes.len(), LENGTH_PREFIX_BYTES * 2 + max_message.len());
        assert_eq!(&bytes[..LENGTH_PREFIX_BYTES], &0u32.to_be_bytes());
        assert_eq!(
            &bytes[LENGTH_PREFIX_BYTES..LENGTH_PREFIX_BYTES * 2],
            &(MAX as u32).to_be_bytes()
        );

        // One byte per read splits both the prefix and the payload.
        let mut split_reader = Stream::with_max_frame(reader(bytes, 1), null_writer(), MAX);
        let mut out = [0u8; MAX];
        let empty_len = split_reader
            .read_frame(&mut out)
            .await
            .expect("read empty frame");
        assert_eq!(empty_len, 0);
        let max_len = split_reader
            .read_frame(&mut out)
            .await
            .expect("read max frame");
        assert_eq!(max_len, MAX);
        assert_eq!(&out[..max_len], max_message.as_slice());
    }

    #[tokio::test]
    async fn rejects_frames_over_the_configured_maximum() {
        let mut writer = Stream::with_max_frame(
            reader(Vec::new(), 1),
            Box::new(VecWriter {
                data: Arc::new(Mutex::new(Vec::new())),
            }),
            4,
        );
        let err = writer
            .write_frame(&[0u8; 5])
            .await
            .expect_err("oversized frame refused");
        assert!(matches!(err, NetError::FrameTooLarge { len: 5, max: 4 }));

        let mut prefix = Vec::new();
        prefix.extend_from_slice(&5u32.to_be_bytes());
        let mut stream = Stream::with_max_frame(reader(prefix, 1), null_writer(), 4);
        let err = stream
            .read_frame(&mut [0u8; 8])
            .await
            .expect_err("oversized prefix refused");
        assert!(matches!(err, NetError::FrameTooLarge { len: 5, max: 4 }));
    }

    #[tokio::test]
    async fn buffer_too_small_keeps_the_prefix_so_the_retry_stays_in_sync() {
        let mut bytes = Vec::new();
        bytes.extend_from_slice(&3u32.to_be_bytes());
        bytes.extend_from_slice(&[1, 2, 3]);
        bytes.extend_from_slice(&2u32.to_be_bytes());
        bytes.extend_from_slice(&[4, 5]);
        let mut stream = Stream::with_max_frame(reader(bytes, 1), null_writer(), 16);

        let err = stream
            .read_frame(&mut [0u8; 2])
            .await
            .expect_err("output buffer too small");
        assert!(matches!(
            err,
            NetError::BufferTooSmall {
                needed: 3,
                capacity: 2
            }
        ));

        let mut out = [0u8; 3];
        let len = stream
            .read_frame(&mut out)
            .await
            .expect("retry reads the pending frame");
        assert_eq!(len, 3);
        assert_eq!(&out[..len], &[1, 2, 3]);

        let next = stream
            .read_frame(&mut out)
            .await
            .expect("next frame stays aligned");
        assert_eq!(next, 2);
        assert_eq!(&out[..next], &[4, 5]);
    }

    #[tokio::test]
    async fn rejects_eof_in_the_prefix() {
        let mut stream = Stream::with_max_frame(reader(vec![0, 0], 1), null_writer(), 16);
        let err = stream
            .read_frame(&mut [0u8; 4])
            .await
            .expect_err("truncated prefix");
        assert!(matches!(err, NetError::UnexpectedEof { needed: 4, got: 2 }));
    }

    #[tokio::test]
    async fn gathered_frames_are_the_bytes_of_single_ones() {
        let written = || VecWriter {
            data: Arc::default(),
        };
        let (single, gathered) = (written(), written());
        let stream = |writer: &VecWriter| {
            Stream::new(
                Box::new(ChunkReader {
                    data: Vec::new(),
                    position: 0,
                    max_chunk: 1,
                }),
                Box::new(writer.clone()),
            )
        };
        let file = format!("sixm-gathered-{}.sixmrec", std::process::id());
        let file = std::env::temp_dir().join(file);
        let header = RecordHeader::new(CaptureRole::Server, "gathered");
        let config = RecordConfig::default();
        let clock = Arc::new(SystemClock);
        let recording = Recording::create(&file, &config, &header, clock, None).expect("create");
        let recorder = recording.handle().connection();
        let all = stream(&gathered).recorded(Some(recorder));
        let (mut one, mut all) = (stream(&single).split().1, all.split().1);
        for payload in [&b"first"[..], b"", b"third"] {
            one.write_frame(payload).await.expect("written");
            all.gather(payload).expect("fits");
        }
        assert!(gathered.data.lock().expect("lock").is_empty());
        all.write_gathered().await.expect("written");
        assert_eq!(
            *gathered.data.lock().expect("lock"),
            *single.data.lock().expect("lock")
        );

        // And a recording has each frame, not the one write.
        recording.finish();
        let bytes = std::fs::read(&file).expect("recording");
        std::fs::remove_file(&file).ok();
        let mut reader = RecordReader::new(bytes.as_slice()).expect("header");
        let mut recorded = Vec::new();
        while let Some(frame) = reader.next_frame().expect("frame") {
            if frame.kind == RecordKind::StreamOut {
                recorded.push(frame.payload.to_vec());
            }
        }
        assert_eq!(recorded, [&b"first"[..], b"", b"third"]);
    }
}
