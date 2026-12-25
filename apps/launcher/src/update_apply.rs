//! Puts a new launcher in the place of the old one (launcher.md §7.4).
//!
//! Windows does not let anybody replace a program that runs. So the launcher copies itself, starts
//! the copy as this helper, and ends. The helper waits for that, replaces the file, and starts what is
//! there then: the new launcher, or after any trouble the old one, which finds the reason in
//! `last-error.txt`.
//!
//! Linux does let, so there is no helper: once its window is closed, the launcher replaces its own
//! file and becomes what is in it then, in the same process (M10-008).

use std::ffi::OsString;
#[cfg(unix)]
use std::os::unix::fs::MetadataExt;
#[cfg(unix)]
use std::os::unix::process::CommandExt;
use std::path::{Path, PathBuf};
use std::process::Command;
#[cfg(unix)]
use std::sync::{Mutex, PoisonError};
use std::time::Duration;
use std::{fs, io};

use semver::Version;
use sixm_layers::process::wait_for_end;
use sixm_layers::{Download, FileDigest, InstallPlan, install};

use crate::args;
use crate::error::Error;

pub const FLAG: &str = "--apply-update";
/// A launcher ends in well under a second. One that hangs may not block an update for ever.
const PATIENCE: Duration = Duration::from_secs(30);
const REASON: &str = "last-error.txt";

/// What [`finish`] has to do, on Linux.
#[cfg(unix)]
static WAITING: Mutex<Option<Swap>> = Mutex::new(None);

/// What the old launcher tells the helper.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Swap {
    /// The old launcher.
    pub pid: u32,
    /// The new one, in the folder for updates.
    pub staged: PathBuf,
    /// What it has to be. It is checked again: the folder is open to other programs of this user.
    pub sha256: FileDigest,
    /// The place of both.
    pub target: PathBuf,
    /// Where the user was about to go. The only thing that the next launcher is told.
    pub link: Option<String>,
}

impl Swap {
    /// Reads what [`Swap::arguments`] wrote. Every argument has its place, so nothing in a path or a
    /// link can turn into another one.
    pub fn parse(arguments: &[OsString]) -> Result<Self, Error> {
        let (known, link) = match arguments {
            [known @ .., link] if known.len() == 8 => (known, Some(link)),
            known => (known, None),
        };
        let [wait, pid, replace, staged, sha, sha256, to, target] = known else {
            return Err(Error::Arguments);
        };
        if [wait, replace, sha, to] != ["--wait-pid", "--replace", "--sha256", "--target"] {
            return Err(Error::Arguments);
        }
        let text = |it: &OsString| it.to_str().map(str::to_owned).ok_or(Error::Arguments);
        let link = link.map(text).transpose()?;
        if link.as_ref().is_some_and(|it| args::target(it).is_err()) {
            return Err(Error::Arguments);
        }
        let (staged, target) = (PathBuf::from(staged), PathBuf::from(target));
        if !staged.is_absolute() || !target.is_absolute() {
            return Err(Error::Arguments);
        }
        Ok(Self {
            pid: text(pid)?.parse().map_err(|_| Error::Arguments)?,
            staged,
            sha256: text(sha256)?.try_into().map_err(|_| Error::Arguments)?,
            target,
            link,
        })
    }

    /// Only Windows has a helper to tell.
    #[cfg(any(not(unix), test))]
    fn arguments(&self) -> Vec<OsString> {
        let mut arguments: Vec<OsString> = vec![
            FLAG.into(),
            "--wait-pid".into(),
            self.pid.to_string().into(),
            "--replace".into(),
            self.staged.clone().into(),
            "--sha256".into(),
            self.sha256.to_string().into(),
            "--target".into(),
            self.target.clone().into(),
        ];
        arguments.extend(self.link.clone().map(OsString::from));
        arguments
    }

    fn folder(&self) -> &Path {
        self.staged.parent().unwrap_or(Path::new(""))
    }

    /// Remembers the swap for [`finish`]. This process has to end soon after.
    #[cfg(unix)]
    pub fn begin(&self) -> io::Result<()> {
        *WAITING.lock().unwrap_or_else(PoisonError::into_inner) = Some(self.clone());
        Ok(())
    }

    /// Starts the helper. This process has to end soon after.
    #[cfg(not(unix))]
    pub fn begin(&self) -> io::Result<()> {
        let name = format!("sixm-launcher-helper{}", std::env::consts::EXE_SUFFIX);
        let helper = self.folder().join(name);
        fs::copy(&self.target, &helper)?;
        Command::new(helper).args(self.arguments()).spawn()?;
        Ok(())
    }

    /// What the helper does. There is no window and no log: the next launcher tells the user.
    pub fn run(&self) -> Result<(), String> {
        self.run_with(Some(PATIENCE), |program, link| {
            Command::new(program).args(link).spawn().map(drop)
        })
    }

    /// `patience` is how long to wait for the old launcher. None: it is this process.
    fn run_with(
        &self,
        patience: Option<Duration>,
        start: impl Fn(&Path, Option<&str>) -> io::Result<()>,
    ) -> Result<(), String> {
        let plan = self.plan();
        let link = self.link.as_deref();
        let waited = patience.map_or(Ok(()), |it| self.wait(it));
        let result = waited.and_then(|()| self.replace(&plan)).and_then(|()| {
            start(&self.target, link).map_err(|error| {
                let back = install::revert(&plan);
                let back = back.map_or_else(|error| error.to_string(), |()| String::new());
                format!("the new launcher does not start: {error}\n{back}")
            })
        });
        match &result {
            // Nothing needs them any more. A file that stays is in nobody's way.
            Ok(()) => {
                let _ = fs::remove_file(&plan.backup);
                let _ = fs::remove_file(&self.staged);
            }
            Err(reason) => {
                let reason = format!("{}\n{}", reason.trim_end(), self.staged.display());
                let _ = fs::write(self.folder().join(REASON), reason);
                let _ = start(&self.target, link);
            }
        }
        result
    }

    fn plan(&self) -> InstallPlan {
        let beside = |ending| {
            let mut name = self.target.clone().into_os_string();
            name.push(ending);
            PathBuf::from(name)
        };
        InstallPlan {
            target: self.target.clone(),
            staged: beside(".part"),
            backup: beside(".old"),
        }
    }

    fn wait(&self, patience: Duration) -> Result<(), String> {
        match wait_for_end(self.pid, patience) {
            Ok(true) => Ok(()),
            Ok(false) => {
                let (pid, seconds) = (self.pid, patience.as_secs());
                Err(format!(
                    "the launcher (process {pid}) runs after {seconds} s"
                ))
            }
            Err(error) => Err(format!("cannot wait for the launcher: {error}")),
        }
    }

    fn replace(&self, plan: &InstallPlan) -> Result<(), String> {
        let download = Download {
            path: self.staged.clone(),
            // Only for the record that this helper does not keep.
            version: Version::new(0, 0, 0),
            sha256: self.sha256,
        };
        let done = install::swap(plan, &download);
        done.map(drop).map_err(|error| error.to_string())
    }
}

/// Puts the new launcher in place and becomes it, if one is waiting. Everything that has to be on
/// disk must be there: this returns only when nothing waits, or when not even the old launcher starts.
#[cfg(unix)]
pub fn finish() -> Result<(), String> {
    let waiting = WAITING
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .take();
    let Some(swap) = waiting else {
        return Ok(());
    };
    // `exec` comes back only when it could not start the program.
    swap.run_with(None, |program, link| {
        Err(Command::new(program).args(link).exec())
    })
}

/// Windows has the helper for it.
#[cfg(not(unix))]
pub fn finish() -> Result<(), String> {
    Ok(())
}

/// Why this launcher cannot replace itself: somebody else put it where it is, a package manager
/// or an administrator. `own` is a folder of this user, to compare the owners with. Writes nothing.
#[cfg(unix)]
pub fn kept_by_another(program: &Path, own: &Path) -> Option<String> {
    let folder = program.parent()?;
    let is_ours = fs::metadata(folder).and_then(|found| {
        let user = fs::metadata(own)?.uid();
        Ok(found.uid() == user && found.mode() & 0o200 != 0)
    });
    // What cannot be looked at fails at the swap, with its own words.
    if is_ours.unwrap_or(true) {
        return None;
    }
    let package = package_of(program);
    let program = program.display();
    Some(match package {
        Some((package, upgrade)) => {
            format!("{program} is of the package {package}. Update it with: {upgrade} {package}")
        }
        None => format!(
            "{program} is in a folder that is not yours to write to. Update it the way it was installed."
        ),
    })
}

/// Nobody owns a program of Windows: the helper says when it cannot be replaced.
#[cfg(not(unix))]
pub fn kept_by_another(_program: &Path, _own: &Path) -> Option<String> {
    None
}

/// The package that `program` is of, and the command that updates one.
#[cfg(unix)]
fn package_of(program: &Path) -> Option<(String, &'static str)> {
    const MANAGERS: [(&str, &[&str], &str); 3] = [
        ("dpkg-query", &["-S"], "sudo apt install --only-upgrade"),
        ("rpm", &["-qf", "--qf", "%{NAME}"], "sudo dnf upgrade"),
        ("pacman", &["-Qoq"], "sudo pacman -S"),
    ];
    MANAGERS.iter().find_map(|(query, arguments, upgrade)| {
        let mut ask = Command::new(query);
        let answer = ask.args(*arguments).arg(program).output().ok()?;
        // `dpkg` says `name: /the/file`, the others only the name.
        let said = String::from_utf8(answer.stdout).ok()?;
        let name = said.split([':', '\n']).next()?.trim();
        let is_found = answer.status.success() && !name.is_empty();
        is_found.then(|| (name.to_owned(), *upgrade))
    })
}

/// Removes what the last swap kept of the launcher before, if `program` is the one that runs now.
/// The helper of Windows does this itself; on Linux nothing of the old launcher is left to do it.
#[cfg(unix)]
pub fn forget_old(program: &Path) {
    let mut old = program.as_os_str().to_owned();
    old.push(".old");
    // There is none but right after an update.
    let _ = fs::remove_file(old);
}

/// What went wrong the last time, once. Without a reason there is nothing left to do with what is in
/// the folder.
pub fn take_reason(updates: &Path) -> Option<String> {
    let path = updates.join(REASON);
    let reason = fs::read_to_string(&path).ok();
    match reason {
        Some(_) => drop(fs::remove_file(&path)),
        // The helper may be on its way out, and then the next start gets it.
        None => drop(fs::remove_dir_all(updates)),
    }
    reason
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::process::Stdio;

    use super::*;

    /// A folder with an old and a new launcher, and a process that has ended.
    fn swap(name: &str) -> Swap {
        let folder = std::env::temp_dir().join(format!("sixm-apply-{name}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&folder);
        let updates = folder.join("updates");
        fs::create_dir_all(&updates).expect("folders");
        let (staged, target) = (updates.join("new launcher"), folder.join("launcher"));
        fs::write(&staged, "new").expect("a file");
        fs::write(&target, "old").expect("a file");
        let mut gone = child(&["--list"]);
        gone.wait().expect("it ends");
        Swap {
            pid: gone.id(),
            staged,
            sha256: FileDigest::of(b"new"),
            target,
            link: Some("sixm://play.example.net:7".to_owned()),
        }
    }

    /// This test program, which is there on every system.
    fn child(arguments: &[&str]) -> std::process::Child {
        let program = std::env::current_exe().expect("this program");
        let mut command = Command::new(program);
        command.args(arguments).stdout(Stdio::null());
        command.stdin(Stdio::piped()).spawn().expect("started")
    }

    /// Runs the helper, and returns what it started: what was in the file then, and the link.
    fn run(swap: &Swap, patience: Option<Duration>) -> (Result<(), String>, Vec<(String, String)>) {
        let started = RefCell::new(Vec::new());
        let result = swap.run_with(patience, |program, link| {
            assert_eq!(program, swap.target);
            let what = fs::read_to_string(program)?;
            let link = link.unwrap_or_default().to_owned();
            started.borrow_mut().push((what, link));
            Ok(())
        });
        (result, started.into_inner())
    }

    fn start(what: &str) -> (String, String) {
        (what.to_owned(), "sixm://play.example.net:7".to_owned())
    }

    #[test]
    fn already_gone_pid_copies_immediately() {
        let swap = swap("gone");
        let (result, started) = run(&swap, Some(Duration::ZERO));
        assert_eq!(result, Ok(()));
        assert_eq!(started, [start("new")]);
        assert!(!swap.staged.exists());
        assert!(!swap.plan().backup.exists());
        assert_eq!(take_reason(swap.folder()), None);
        assert!(!swap.folder().exists());
    }

    #[test]
    fn wait_pid_timeout_writes_last_error() {
        let mut swap = swap("hangs");
        // Itself: it does not end before the test does.
        swap.pid = std::process::id();
        let (result, started) = run(&swap, Some(Duration::from_millis(100)));
        result.expect_err("it still runs");
        assert_eq!(started, [start("old")]);
        assert!(swap.staged.exists());
        let reason = take_reason(swap.folder()).expect("a reason");
        assert!(reason.contains(&swap.pid.to_string()), "{reason}");
        assert!(reason.contains("new launcher"), "{reason}");
        assert!(swap.staged.exists());
        assert_eq!(take_reason(swap.folder()), None, "said once");
    }

    #[test]
    fn missing_staged_file_starts_the_old_launcher() {
        let swap = swap("missing");
        fs::remove_file(&swap.staged).expect("removed");
        let (result, started) = run(&swap, Some(Duration::ZERO));
        result.expect_err("nothing to install");
        assert_eq!(started, [start("old")]);
    }

    #[test]
    fn staged_file_hash_mismatch_refuses_the_copy() {
        let swap = swap("mismatch");
        fs::write(&swap.staged, "bad").expect("another program does this");
        let (result, started) = run(&swap, Some(Duration::ZERO));
        result.expect_err("another file");
        assert_eq!(started, [start("old")]);
        let reason = take_reason(swap.folder()).expect("a reason");
        assert!(reason.contains("SHA-256"), "{reason}");
    }

    #[test]
    fn a_new_launcher_that_does_not_start_is_taken_back() {
        let swap = swap("broken");
        let tries = RefCell::new(Vec::new());
        let result = swap.run_with(Some(Duration::ZERO), |program, _| {
            let what = fs::read_to_string(program)?;
            tries.borrow_mut().push(what.clone());
            if what == "new" {
                return Err(io::Error::other("not a program"));
            }
            Ok(())
        });
        result.expect_err("it does not start");
        assert_eq!(tries.into_inner(), ["new", "old"]);
        let reason = take_reason(swap.folder()).expect("a reason");
        assert!(reason.contains("not a program"), "{reason}");
    }

    #[cfg(unix)]
    #[test]
    fn a_launcher_in_a_folder_that_cannot_be_written_stays() {
        use std::os::unix::fs::PermissionsExt;
        let swap = swap("kept");
        let own = swap.folder();
        let folder = swap.target.parent().expect("a folder");
        assert_eq!(kept_by_another(&swap.target, own), None);
        let allow = |mode| fs::set_permissions(folder, fs::Permissions::from_mode(mode));
        allow(0o500).expect("closed");
        let why = kept_by_another(&swap.target, own).expect("not ours");
        allow(0o700).expect("opened");
        assert!(why.contains("not yours to write to"), "{why}");
        assert_eq!(fs::read_to_string(&swap.target).expect("there"), "old");
    }

    #[cfg(unix)]
    #[test]
    fn what_the_last_swap_kept_goes_at_the_next_start() {
        let swap = swap("forget");
        fs::write(swap.plan().backup, "before").expect("a file");
        forget_old(&swap.target);
        assert!(!swap.plan().backup.exists());
        assert!(swap.target.exists());
        forget_old(&swap.target);
    }

    /// Debian and Ubuntu, where CI and the containers of the tests run.
    #[cfg(target_os = "linux")]
    #[test]
    fn the_package_manager_names_the_package_of_a_program() {
        let program = Path::new("/usr/bin/dpkg-query");
        if program.exists() {
            let found = package_of(program).map(|it| it.0);
            assert_eq!(found.as_deref(), Some("dpkg"));
        }
    }

    #[test]
    fn the_helper_reads_what_the_launcher_wrote() {
        let mut swap = swap("arguments");
        let read = |swap: &Swap| Swap::parse(&swap.arguments()[1..]).ok();
        assert_eq!(read(&swap), Some(swap.clone()));
        swap.link = None;
        assert_eq!(read(&swap), Some(swap.clone()));
        for bad in ["--version", "sixm://a?x=1", "play.example.net", ""] {
            swap.link = Some(bad.to_owned());
            assert_eq!(read(&swap), None, "{bad}");
        }
        swap.link = None;
        for at in 1..9 {
            let mut arguments = swap.arguments();
            arguments[at] = "x".into();
            assert!(Swap::parse(&arguments[1..]).is_err(), "{at}");
            arguments.remove(at);
            assert!(Swap::parse(&arguments[1..]).is_err(), "{at}");
        }
        assert!(Swap::parse(&[]).is_err());
    }

    /// Two programs that really run: the old one starts the helper, which is a copy of it, and ends.
    /// The new one writes down how it was called.
    #[cfg(unix)]
    #[test]
    fn two_binaries_replace_each_other() {
        use std::os::unix::fs::PermissionsExt;
        let mut swap = swap("programs");
        let said = swap.folder().join("said");
        let new = format!(
            "#!/bin/sh\necho \"$0 $@\" > '{}.tmp'; mv '{0}.tmp' '{0}'\n",
            said.display()
        );
        fs::write(&swap.staged, &new).expect("a file");
        for file in [&swap.staged, &swap.target] {
            fs::set_permissions(file, fs::Permissions::from_mode(0o755)).expect("may run");
        }
        swap.sha256 = FileDigest::of(new.as_bytes());
        let mut old = Command::new("sleep").arg("0.2").spawn().expect("started");
        swap.pid = old.id();
        let ending = std::thread::spawn(move || old.wait());
        assert_eq!(swap.run(), Ok(()));
        ending.join().expect("no panic").expect("ended");
        let started = std::time::Instant::now();
        while !said.exists() {
            assert!(started.elapsed().as_secs() < 20, "the new one never runs");
            std::thread::sleep(Duration::from_millis(10));
        }
        let expected = format!("{} sixm://play.example.net:7\n", swap.target.display());
        assert_eq!(fs::read_to_string(said).expect("said"), expected);
    }
}
