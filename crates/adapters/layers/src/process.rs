//! Is the layer running, and is there another launcher (launcher.md §5).
//!
//! Windows does not let anybody replace a DLL that a process has loaded, so the launcher looks before
//! it installs and says what to close. It ends no process but those it started itself. A game that
//! starts after the look is caught by the install itself, which reports the locked file.

use std::fs::{self, File, TryLockError};
use std::io;
use std::path::Path;
use std::process::Child;
use std::time::Duration;

use crate::error::{Error, Result};
use crate::layer::LayerProfile;
use crate::platform;

/// The variable that every start of a layer gets, with the id of the launcher. What the layer starts
/// inherits it.
pub const STARTED_VARIABLE: &str = "SIXM_STARTED";

/// Ends a layer that the launcher has started, with everything that came of that start, and nothing
/// else. It can take seconds, so not on the thread of a window.
pub fn end(child: &mut Child) -> io::Result<()> {
    platform::end(child)
}

/// How often to look again while the launcher waits for the user to close the game.
pub const LOOK_AGAIN_AFTER: Duration = Duration::from_secs(1);

/// Looks at the processes of this machine. A trait for the tests.
pub trait ProcessProbe {
    /// The id of a process whose executable is called `exe_name` and lies somewhere below `root`.
    fn running(&self, exe_name: &str, root: &Path) -> io::Result<Option<u32>>;
}

/// The processes that really run. Windows and Linux tell which.
#[derive(Clone, Copy, Debug, Default)]
pub struct SystemProbe;

impl ProcessProbe for SystemProbe {
    /// A process of this name that does not tell where it is counts too. One with more rights than
    /// the launcher does not, and it may well be the layer.
    fn running(&self, exe_name: &str, root: &Path) -> io::Result<Option<u32>> {
        platform::running(exe_name, root)
    }
}

/// Refuses while the layer at `root` runs. Call it right before an install, an update or an
/// uninstall.
pub fn require_closed(probe: &dyn ProcessProbe, profile: &LayerProfile, root: &Path) -> Result<()> {
    for exe in &profile.executables.process_names {
        let pid = probe.running(exe, root).map_err(Error::Processes)?;
        if let Some(pid) = pid {
            let exe = exe.clone();
            return Err(Error::LayerRuns { exe, pid });
        }
    }
    Ok(())
}

/// Waits until the process `pid` of this user has ended, and returns whether it has. One that is gone
/// already has.
pub fn wait_for_end(pid: u32, patience: Duration) -> io::Result<bool> {
    platform::wait_for_end(pid, patience)
}

/// The one launcher that works on the folders of this user. The next one can start when it is
/// dropped, and also when its process ends in any other way.
#[derive(Debug)]
pub struct Instance {
    _lock: File,
}

impl Instance {
    /// Takes the place of the launcher whose data is in `folder`. `None` when another one has it.
    pub fn acquire(folder: &Path) -> io::Result<Option<Self>> {
        fs::create_dir_all(folder)?;
        let mut options = File::options();
        let options = options.write(true).create(true).truncate(false);
        let lock = options.open(folder.join("launcher.lock"))?;
        match lock.try_lock() {
            Ok(()) => Ok(Some(Self { _lock: lock })),
            Err(TryLockError::WouldBlock) => Ok(None),
            Err(TryLockError::Error(error)) => Err(error),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layer::LayerId;
    use crate::profile::profile;

    /// A machine where these processes run, wherever they are.
    struct Fake(&'static [(&'static str, u32)]);

    impl ProcessProbe for Fake {
        fn running(&self, exe_name: &str, _: &Path) -> io::Result<Option<u32>> {
            let mut all = self.0.iter();
            Ok(all.find(|(name, _)| *name == exe_name).map(|(_, pid)| *pid))
        }
    }

    fn closed(probe: &dyn ProcessProbe) -> Result<()> {
        require_closed(probe, profile(LayerId::Larp), Path::new("larp"))
    }

    #[test]
    fn running_process_blocks_the_install() {
        assert!(closed(&Fake(&[("other.exe", 1), ("larp.exe", 7)])).is_err());
    }

    #[test]
    fn absent_process_allows_the_install() {
        assert!(closed(&Fake(&[("other.exe", 1)])).is_ok());
    }

    #[test]
    fn gate_names_the_executable_and_the_pid() {
        let error = closed(&Fake(&[("larp.exe", 7)])).expect_err("it runs");
        assert_eq!(error.to_string(), "close larp.exe first (process 7)");
    }

    /// Nobody knows whether it runs, so nothing is replaced.
    #[test]
    fn a_probe_that_fails_blocks_the_install() {
        struct Blind;
        impl ProcessProbe for Blind {
            fn running(&self, _: &str, _: &Path) -> io::Result<Option<u32>> {
                Err(io::Error::other("no list"))
            }
        }
        assert!(matches!(closed(&Blind), Err(Error::Processes(_))));
    }
}
