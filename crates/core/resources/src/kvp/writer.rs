//! The thread that writes the files, one after the other in the order of the calls.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, SyncSender, sync_channel};
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::JoinHandle;
use std::{fs, io, thread};

use super::{KvpError, at, packed};
use crate::ResourceName;

/// Writes that may wait. With a disk that is slower than that, a script waits too.
const QUEUE: usize = 256;

pub(super) enum Job {
    Write {
        file: PathBuf,
        key: String,
        value: String,
    },
    Remove(PathBuf),
}

enum Message {
    Do(ResourceName, Job),
    /// Answer once everything before is done.
    Flush(SyncSender<()>),
}

/// What the disk refused, until the resource writes again.
type Failures = Arc<Mutex<HashMap<ResourceName, KvpError>>>;

/// Starts its thread with the first write. Dropping it waits for all of them.
#[derive(Default)]
pub(super) struct Writer {
    thread: Option<(SyncSender<Message>, JoinHandle<()>)>,
    failures: Failures,
}

impl Writer {
    pub(super) fn send(&mut self, resource: &ResourceName, job: Job) -> Result<(), KvpError> {
        if self.thread.is_none() {
            let (sender, messages) = sync_channel(QUEUE);
            let failures = Arc::clone(&self.failures);
            let started = thread::Builder::new()
                .name("sixm-kvp".to_owned())
                .spawn(move || work(&messages, &failures));
            let started = started.map_err(at(Path::new("sixm-kvp")))?;
            self.thread = Some((sender, started));
        }
        if let Some((sender, _)) = &self.thread {
            // It takes messages until this end is dropped.
            let _ = sender.send(Message::Do(resource.clone(), job));
        }
        Ok(())
    }

    pub(super) fn take_failure(&self, resource: &ResourceName) -> Option<KvpError> {
        let mut failures = self.failures.lock().unwrap_or_else(PoisonError::into_inner);
        failures.remove(resource)
    }

    pub(super) fn flush(&self) {
        if let Some((sender, _)) = &self.thread {
            let (done, is_done) = sync_channel(1);
            let _ = sender.send(Message::Flush(done));
            let _ = is_done.recv();
        }
    }
}

impl Drop for Writer {
    fn drop(&mut self) {
        if let Some((sender, thread)) = self.thread.take() {
            drop(sender);
            let _ = thread.join();
        }
    }
}

fn work(messages: &Receiver<Message>, failures: &Failures) {
    for message in messages {
        let (resource, job) = match message {
            Message::Do(resource, job) => (resource, job),
            Message::Flush(done) => {
                let _ = done.send(());
                continue;
            }
        };
        if let Err(error) = run(job) {
            // The resource may never write again, so the operator has to know now.
            tracing::error!(%resource, %error, "a value is not stored");
            let mut failures = failures.lock().unwrap_or_else(PoisonError::into_inner);
            failures.insert(resource, error);
        }
    }
}

fn run(job: Job) -> Result<(), KvpError> {
    match job {
        Job::Write { file, key, value } => {
            if let Some(folder) = file.parent() {
                fs::create_dir_all(folder).map_err(at(folder))?;
            }
            let unfinished = file.with_extension("tmp");
            fs::write(&unfinished, packed(&key, &value)).map_err(at(&unfinished))?;
            fs::rename(&unfinished, &file).map_err(at(&file))
        }
        Job::Remove(file) => match fs::remove_file(&file) {
            Err(error) if error.kind() != io::ErrorKind::NotFound => Err(at(&file)(error)),
            _ => Ok(()),
        },
    }
}
