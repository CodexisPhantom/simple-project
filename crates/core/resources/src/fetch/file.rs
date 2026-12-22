//! The files of a package that are missing: how to ask for them, and how one arrives.

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Duration;

use sixm_net::Stream;
use sixm_proto::limits::MAX_CONTROL_FRAME;
use sixm_proto::{ControlMessage, ResourceFileHeader, ResourceWant, WantFile};
use tokio::task::AbortHandle;
use tokio::time::timeout;

use crate::package::digest::Digest;
use crate::store::cache::Part;
use crate::transfer::{Advert, CHUNK_BYTES};
use crate::trust::Tier;

/// Bytes of paths in one want list, so that it fits a control frame.
const WANT_BYTES: usize = MAX_CONTROL_FRAME - 512;

/// A package of which files are missing.
pub(super) struct Download {
    pub advert: Arc<Advert>,
    pub tier: Tier,
    /// By place in the advert.
    pub missing: BTreeMap<usize, Missing>,
}

#[derive(Default)]
pub(super) struct Missing {
    pub have: u64,
    pub was_cut: bool,
    /// Its bytes are coming.
    pub job: Option<AbortHandle>,
}

/// How a file ended.
pub(super) enum End {
    Whole,
    /// It stopped coming.
    Cut,
    /// All of it came, and it is another file.
    Wrong(Digest),
    /// More came than was announced.
    TooLong,
    NotStored(std::io::Error),
}

impl Download {
    /// Asks for these files, each from the first byte that is missing. A long list takes several
    /// messages.
    pub fn wants(&self, files: impl IntoIterator<Item = usize>) -> Vec<ControlMessage> {
        let mut lists: Vec<Vec<WantFile>> = Vec::new();
        let mut left = 0;
        for file in files {
            let path = self.advert.files[file].path.to_string();
            // What a file takes besides its path.
            let bytes = path.len() + 16;
            if bytes > left {
                lists.push(Vec::new());
                left = WANT_BYTES;
            }
            left = left.saturating_sub(bytes);
            let have = self.missing.get(&file).map_or(0, |it| it.have);
            if let Some(list) = lists.last_mut() {
                list.push(WantFile { path, have });
            }
        }
        let package_digest = self.advert.digest;
        let wants = lists.into_iter().map(|files| ResourceWant {
            package_digest,
            files,
        });
        let messages = wants.map(|want| ControlMessage::ResourceWantList { wants: vec![want] });
        messages.collect()
    }
}

/// Reads which file a stream has. `None` when it does not say.
pub(super) async fn read_header(mut stream: Stream) -> Option<(Stream, ResourceFileHeader)> {
    let mut frame = [0; MAX_CONTROL_FRAME];
    let len = stream.read_frame(&mut frame).await.ok()?;
    let header = ResourceFileHeader::read(&frame[..len]).ok()?;
    Some((stream, header))
}

/// Writes the `left` bytes of a file that are missing behind the first `from`, and checks it.
pub(super) async fn receive(
    mut stream: Stream,
    part: Part,
    from: u64,
    mut left: u64,
    stall: Duration,
) -> End {
    let part = Arc::new(part);
    let opened = Arc::clone(&part);
    let mut file = match blocking(move || opened.open(from)).await {
        Ok(file) => file,
        Err(error) => return End::NotStored(error),
    };
    while left > 0 {
        let mut chunk = Vec::with_capacity(CHUNK_BYTES + MAX_CONTROL_FRAME);
        let mut is_cut = false;
        while left > 0 && !is_cut && chunk.len() < CHUNK_BYTES {
            let start = chunk.len();
            chunk.resize(start + MAX_CONTROL_FRAME, 0);
            let read = timeout(stall, stream.read_frame(&mut chunk[start..])).await;
            // An empty frame is no progress either.
            let len = read.ok().and_then(Result::ok).unwrap_or(0);
            chunk.truncate(start + len);
            is_cut = len == 0;
            match left.checked_sub(len as u64) {
                Some(rest) => left = rest,
                None => return End::TooLong,
            }
        }
        // What came before the cut is kept: the server goes on behind it.
        let written = blocking(move || {
            let written = std::io::Write::write_all(&mut file, &chunk);
            written.map(|()| file)
        });
        file = match written.await {
            Ok(file) => file,
            Err(error) => return End::NotStored(error),
        };
        if is_cut {
            return End::Cut;
        }
    }
    let finished = blocking(move || {
        // Windows does not rename a file that is open.
        drop(file);
        part.finish()
    });
    match finished.await {
        Ok(Ok(())) => End::Whole,
        Ok(Err(actual)) => End::Wrong(actual),
        Err(error) => End::NotStored(error),
    }
}

/// Runs `work` where it may wait for the disk.
pub(super) async fn blocking<T: Send + 'static>(work: impl FnOnce() -> T + Send + 'static) -> T {
    match tokio::task::spawn_blocking(work).await {
        Ok(done) => done,
        Err(error) if error.is_panic() => std::panic::resume_unwind(error.into_panic()),
        // The runtime is shutting down, and drops this future too.
        Err(_) => std::future::pending().await,
    }
}
