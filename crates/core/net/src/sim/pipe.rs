//! Delays the bytes of a reliable stream, in order and without a loss.

use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use sixm_telemetry::{Clock, MonotonicUs};
use tokio::io::{
    AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt, DuplexStream, ReadBuf, duplex,
};
use tokio::sync::mpsc;
use tokio::task::JoinHandle;

use super::link::after;
use crate::stream::{BoxReader, BoxWriter};

/// Bytes read from one side at a time.
const CHUNK: usize = 4096;
/// Chunks on their way. A full link makes the writer wait.
const CHUNKS: usize = 64;

/// Sleeps until `clock` says `due`.
pub(super) async fn sleep_until(clock: &dyn Clock, due: MonotonicUs) {
    while let Ok(left @ 1..) = u64::try_from(due.0.saturating_sub(clock.monotonic_us().0)) {
        tokio::time::sleep(Duration::from_micros(left)).await;
    }
}

pub(super) fn delay_reader(from: BoxReader, delay: Duration, clock: &Arc<dyn Clock>) -> BoxReader {
    if delay.is_zero() {
        return from;
    }
    let (pipe, to) = duplex(CHUNK);
    let carrier = tokio::spawn(carry(from, to, delay, Arc::clone(clock)));
    Box::new(Delayed {
        pipe,
        carrier: Some(carrier),
    })
}

pub(super) fn delay_writer(to: BoxWriter, delay: Duration, clock: &Arc<dyn Clock>) -> BoxWriter {
    if delay.is_zero() {
        return to;
    }
    let (pipe, from) = duplex(CHUNK);
    let carrier = tokio::spawn(carry(from, to, delay, Arc::clone(clock)));
    Box::new(Delayed {
        pipe,
        carrier: Some(carrier),
    })
}

/// Copies `from` into `to`, `delay` later, then ends `to`.
async fn carry(
    mut from: impl AsyncRead + Unpin,
    mut to: impl AsyncWrite + Unpin,
    delay: Duration,
    clock: Arc<dyn Clock>,
) -> io::Result<()> {
    let (sender, mut chunks) = mpsc::channel::<(MonotonicUs, Vec<u8>)>(CHUNKS);
    let clock = clock.as_ref();
    let read = async move {
        let mut buffer = vec![0; CHUNK];
        loop {
            let read = from.read(&mut buffer).await?;
            let due = after(clock.monotonic_us(), delay);
            if read == 0 || sender.send((due, buffer[..read].to_vec())).await.is_err() {
                return Ok(());
            }
        }
    };
    let write = async move {
        while let Some((due, bytes)) = chunks.recv().await {
            sleep_until(clock, due).await;
            to.write_all(&bytes).await?;
        }
        to.shutdown().await
    };
    // Not `try_join`: what was read before an error still arrives.
    let (read, written) = tokio::join!(read, write);
    written.and(read)
}

/// This side of a delayed stream. The task keeps going when it is dropped, until what was written
/// has arrived.
struct Delayed {
    pipe: DuplexStream,
    /// `None` once it has ended and its result was given.
    carrier: Option<JoinHandle<io::Result<()>>>,
}

impl Delayed {
    /// How the task ended, once it has.
    fn poll_carrier(&mut self, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        let Some(carrier) = &mut self.carrier else {
            return Poll::Ready(Ok(()));
        };
        let ended = ready!(Pin::new(carrier).poll(cx));
        self.carrier = None;
        Poll::Ready(ended.map_err(io::Error::other).flatten())
    }
}

impl AsyncRead for Delayed {
    fn poll_read(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        buffer: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let before = buffer.filled().len();
        ready!(Pin::new(&mut self.pipe).poll_read(cx, buffer))?;
        if buffer.filled().len() > before || buffer.remaining() == 0 {
            return Poll::Ready(Ok(()));
        }
        // The end, or an error that the pipe could not carry.
        self.poll_carrier(cx)
    }
}

impl AsyncWrite for Delayed {
    fn poll_write(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        Pin::new(&mut self.pipe).poll_write(cx, bytes)
    }

    fn poll_flush(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        Pin::new(&mut self.pipe).poll_flush(cx)
    }

    /// Ready once the peer has everything, like the shutdown of the stream behind it.
    fn poll_shutdown(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<io::Result<()>> {
        ready!(Pin::new(&mut self.pipe).poll_shutdown(cx))?;
        self.poll_carrier(cx)
    }
}
