//! Starts `sixm-ui-helper` out of a checked bundle on Linux (ui.md §8 and §9).
//!
//! The helper gets one socket, over which the memory for the pictures goes too, and nothing else of
//! the client: no other descriptor, not its environment. It and every process of CEF are one process
//! group, which ends when the client lets go of it. A client that dies closes the socket, and the
//! helper ends itself.

use std::ffi::OsString;
use std::io::{self, Write};
use std::net::Shutdown;
use std::os::fd::{AsFd as _, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::PathBuf;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use rustix::process::{Pid, Signal, kill_process_group};

use crate::client::{Connection, HelperProcess, Launch, SharedHandle};
use crate::install::{check_install, report_mismatch};
use crate::picture::{self, Picture, Reader};

/// What Chromium and its fonts need of the environment. `PATH` is made anew.
const VARIABLES: [&str; 9] = [
    "HOME",
    "LANG",
    "LC_ALL",
    "LC_CTYPE",
    "TMPDIR",
    "XDG_CACHE_HOME",
    "XDG_CONFIG_HOME",
    "XDG_DATA_HOME",
    "XDG_RUNTIME_DIR",
];

/// How long the next helper waits for the one before it to end.
const END: Duration = Duration::from_secs(5);

/// Starts the helper of the bundle below `data_dir`, one at a time: the next one starts only once
/// the one before has ended.
pub struct BundleLauncher {
    data_dir: PathBuf,
    newest: Arc<Mutex<Option<Reader>>>,
    /// The helper that was started last.
    last: Mutex<Option<Started>>,
}

struct Started {
    /// Closes once the helper has ended.
    ended: Receiver<()>,
    /// Of its bundle.
    version: String,
}

impl BundleLauncher {
    /// `data_dir` is the install root of SixM.
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            newest: Arc::default(),
            last: Mutex::new(None),
        }
    }

    fn last(&self) -> MutexGuard<'_, Option<Started>> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// Where the pictures of the helpers this starts are read.
    pub fn pictures(&self) -> Pictures {
        Pictures {
            newest: self.newest.clone(),
            reader: None,
        }
    }
}

/// The pictures of the pages, for the side that draws them.
pub struct Pictures {
    /// The reader of a helper that was started since the last look.
    newest: Arc<Mutex<Option<Reader>>>,
    reader: Option<Reader>,
}

impl Pictures {
    /// The newest picture of the newest helper. It never waits.
    pub fn latest(&mut self) -> Option<Picture<'_>> {
        if let Ok(mut newest) = self.newest.try_lock()
            && let Some(reader) = newest.take()
        {
            self.reader = Some(reader);
        }
        self.reader.as_mut()?.latest()
    }
}

/// A helper that runs. Dropping it ends it.
struct Running {
    child: Child,
    socket: UnixStream,
    /// Dropped after `drop` has waited for the child.
    _ended: Sender<()>,
}

impl Drop for Running {
    fn drop(&mut self) {
        // Both streams end, whoever else still has the socket.
        let _ = self.socket.shutdown(Shutdown::Both);
        let _ = kill_process_group(Pid::from_child(&self.child), Signal::KILL);
        let _ = self.child.wait();
    }
}

impl HelperProcess for Running {
    /// There are no handles here: a helper that names a texture talks nonsense, and is ended.
    fn duplicate(&self, _: u32) -> io::Result<Box<dyn SharedHandle>> {
        Err(io::ErrorKind::Unsupported.into())
    }
}

/// The client's end for writing: the first frame takes the memory for the pictures along.
struct WithMemory {
    socket: UnixStream,
    memory: Option<OwnedFd>,
}

impl Write for WithMemory {
    fn write(&mut self, bytes: &[u8]) -> io::Result<usize> {
        let Some(memory) = &self.memory else {
            return self.socket.write(bytes);
        };
        let written = picture::send(&self.socket, bytes, memory.as_fd())?;
        self.memory = None;
        Ok(written)
    }

    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Launch for BundleLauncher {
    fn launch(&self) -> io::Result<Connection> {
        // Held until the new one is there: never two at once.
        let mut last = self.last();
        if let Some(it) = &*last
            && it.ended.recv_timeout(END) == Err(RecvTimeoutError::Timeout)
        {
            return Err(io::Error::other("the last browser does not end"));
        }
        let install = check_install(&self.data_dir).map_err(io::Error::other)?;
        let (memory, mapped) = picture::create()?;
        let reader = Reader::new(mapped);
        let (ours, theirs) = UnixStream::pair()?;
        let mut command = Command::new(&install.helper_path);
        command
            .stdin(OwnedFd::from(theirs))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .env_clear()
            .envs(environment(std::env::vars_os()))
            .current_dir(&install.install_root)
            .process_group(0);
        // Nothing else of this process, also not what it left inheritable. SAFETY: one system call,
        // which is sound between fork and exec. Marked, not closed: the pipe on which std reports a
        // failed exec is among them.
        unsafe {
            command.pre_exec(|| {
                let marked = libc::syscall(
                    libc::SYS_close_range,
                    3,
                    u32::MAX,
                    libc::CLOSE_RANGE_CLOEXEC,
                );
                if marked != 0 {
                    return Err(io::Error::last_os_error());
                }
                Ok(())
            });
        }
        let child = command.spawn()?;
        // Ours of the helper's end goes now, so that each side hears when the other one is gone.
        drop(command);
        let (sender, ended) = mpsc::channel();
        let running = Running {
            child,
            socket: ours.try_clone()?,
            _ended: sender,
        };
        *last = Some(Started {
            ended,
            version: install.version,
        });
        *self.newest.lock().unwrap_or_else(PoisonError::into_inner) = Some(reader);
        Ok(Connection {
            from_helper: Box::new(ours.try_clone()?),
            to_helper: Box::new(WithMemory {
                socket: ours,
                memory: Some(memory),
            }),
            process: Box::new(running),
        })
    }

    fn wrong_protocol(&self, found: u32) {
        if let Some(it) = &*self.last() {
            tracing::warn!(found, "the helper of the bundle speaks another protocol");
            report_mismatch(&self.data_dir, &it.version);
        }
    }
}

/// The environment of the helper: only what it needs.
fn environment(variables: impl Iterator<Item = (OsString, OsString)>) -> Vec<(OsString, OsString)> {
    let mut kept: Vec<_> = variables
        .filter(|(name, _)| VARIABLES.iter().any(|it| name == it))
        .collect();
    kept.push(("PATH".into(), "/usr/bin:/bin".into()));
    kept
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::environment;

    #[test]
    fn only_what_is_needed_reaches_the_helper() {
        let variables = [
            ("HOME", "/home/a"),
            ("PATH", "/tmp/evil"),
            ("LD_PRELOAD", "/tmp/evil.so"),
            ("CHROME_DEVEL_SANDBOX", "/tmp/evil"),
        ];
        let variables = variables.map(|(name, value)| (name.into(), OsString::from(value)));
        assert_eq!(
            environment(variables.into_iter()),
            [
                ("HOME".into(), "/home/a".into()),
                ("PATH".into(), "/usr/bin:/bin".into())
            ]
        );
    }
}
