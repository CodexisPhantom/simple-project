//! The control stream of a replayed connection, as the bytes `Stream` reads and writes.

use std::collections::VecDeque;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, Waker};

use tokio::io::{AsyncRead, AsyncWrite, ReadBuf};

use super::super::format::RecordKind;
use super::Shared;
use crate::stream::LENGTH_PREFIX_BYTES;

/// The released messages, framed as they were on the wire.
#[derive(Default)]
pub(super) struct Inbound {
    bytes: VecDeque<u8>,
    ended: bool,
    reader: Option<Waker>,
}

impl Inbound {
    pub(super) fn push_message(&mut self, payload: &[u8]) {
        // A recorded payload is at most `MAX_PAYLOAD` bytes.
        self.bytes.extend((payload.len() as u32).to_be_bytes());
        self.bytes.extend(payload);
        self.wake();
    }

    pub(super) fn end(&mut self) {
        self.ended = true;
        self.wake();
    }

    fn wake(&mut self) {
        if let Some(reader) = self.reader.take() {
            reader.wake();
        }
    }
}

/// One half of the stream.
pub(super) struct End {
    shared: Arc<Shared>,
    connection: usize,
    /// Written bytes that do not make a whole message yet.
    partial: Vec<u8>,
}

impl End {
    pub(super) fn new(shared: Arc<Shared>, connection: usize) -> Self {
        Self {
            shared,
            connection,
            partial: Vec::new(),
        }
    }
}

impl AsyncRead for End {
    fn poll_read(
        self: Pin<&mut Self>,
        cx: &mut Context<'_>,
        out: &mut ReadBuf<'_>,
    ) -> Poll<io::Result<()>> {
        let mut state = self.shared.lock();
        let inbound = &mut state.connections[self.connection].stream;
        if inbound.bytes.is_empty() && !inbound.ended {
            inbound.reader = Some(cx.waker().clone());
            return Poll::Pending;
        }
        let len = out.remaining().min(inbound.bytes.len());
        for byte in inbound.bytes.drain(..len) {
            out.put_slice(&[byte]);
        }
        Poll::Ready(Ok(()))
    }
}

impl AsyncWrite for End {
    fn poll_write(
        mut self: Pin<&mut Self>,
        _: &mut Context<'_>,
        bytes: &[u8],
    ) -> Poll<io::Result<usize>> {
        self.partial.extend_from_slice(bytes);
        while let Some((prefix, rest)) = self.partial.split_first_chunk::<LENGTH_PREFIX_BYTES>() {
            let len = u32::from_be_bytes(*prefix) as usize;
            let Some(payload) = rest.get(..len) else {
                break;
            };
            self.shared
                .produce(self.connection, RecordKind::StreamOut, payload);
            self.partial.drain(..LENGTH_PREFIX_BYTES + len);
        }
        Poll::Ready(Ok(bytes.len()))
    }

    fn poll_flush(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }

    fn poll_shutdown(self: Pin<&mut Self>, _: &mut Context<'_>) -> Poll<io::Result<()>> {
        Poll::Ready(Ok(()))
    }
}
