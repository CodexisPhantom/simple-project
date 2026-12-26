//! Starts `sixm-ui-helper` out of a checked bundle (ui.md §8).
//!
//! The helper gets two pipe ends and nothing else of the game: no other handle, not its environment.
//! It runs in a job that ends it, and every process it started, when the game lets go of it or dies.

use std::ffi::{OsStr, OsString};
use std::io;
use std::os::windows::ffi::OsStrExt as _;
use std::os::windows::io::{AsRawHandle as _, FromRawHandle as _, OwnedHandle, RawHandle};
use std::path::PathBuf;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

use windows_sys::Win32::Foundation::{
    DUPLICATE_SAME_ACCESS, DuplicateHandle, HANDLE, HANDLE_FLAG_INHERIT, SetHandleInformation,
    WAIT_OBJECT_0,
};
use windows_sys::Win32::System::JobObjects::{
    AssignProcessToJobObject, CreateJobObjectW, JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE,
    JOBOBJECT_EXTENDED_LIMIT_INFORMATION, JobObjectExtendedLimitInformation,
    SetInformationJobObject,
};
use windows_sys::Win32::System::Threading::{
    CREATE_SUSPENDED, CREATE_UNICODE_ENVIRONMENT, CreateProcessW, DeleteProcThreadAttributeList,
    EXTENDED_STARTUPINFO_PRESENT, GetCurrentProcess, InitializeProcThreadAttributeList,
    PROC_THREAD_ATTRIBUTE_HANDLE_LIST, PROCESS_INFORMATION, ResumeThread, STARTUPINFOEXW,
    TerminateProcess, UpdateProcThreadAttribute, WaitForSingleObject,
};

use crate::client::{Connection, HelperProcess, Launch, SharedHandle};
use crate::helper::{IN_ARGUMENT, OUT_ARGUMENT};
use crate::install::{check_install, report_mismatch};

/// What Windows and Chromium need of the environment. `PATH` is made anew.
const VARIABLES: [&str; 17] = [
    "ALLUSERSPROFILE",
    "APPDATA",
    "HOMEDRIVE",
    "HOMEPATH",
    "LOCALAPPDATA",
    "NUMBER_OF_PROCESSORS",
    "PROCESSOR_ARCHITECTURE",
    "PROGRAMDATA",
    "PROGRAMFILES",
    "PROGRAMFILES(X86)",
    "PROGRAMW6432",
    "SYSTEMDRIVE",
    "SYSTEMROOT",
    "TEMP",
    "TMP",
    "USERPROFILE",
    "WINDIR",
];

/// How long the next helper waits for the one before it to end.
const END_MS: u32 = 5_000;

/// Starts the helper of the bundle below `data_dir`, one at a time: the next one starts only once
/// the one before has ended.
pub struct BundleLauncher {
    data_dir: PathBuf,
    /// The helper that was started last.
    last: Mutex<Option<Started>>,
}

struct Started {
    process: Arc<OwnedHandle>,
    /// Of its bundle.
    version: String,
}

impl BundleLauncher {
    /// `data_dir` is the install root, `%LOCALAPPDATA%\SixM`.
    pub fn new(data_dir: PathBuf) -> Self {
        Self {
            data_dir,
            last: Mutex::new(None),
        }
    }

    fn last(&self) -> MutexGuard<'_, Option<Started>> {
        self.last.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

/// A helper that runs. Dropping it ends it: the job closes first.
struct Running {
    _job: OwnedHandle,
    process: Arc<OwnedHandle>,
}

struct Shared(OwnedHandle);

impl SharedHandle for Shared {
    fn value(&self) -> u32 {
        // Windows keeps 32 bits of a handle.
        self.0.as_raw_handle() as usize as u32
    }
}

impl HelperProcess for Running {
    fn duplicate(&self, handle: u32) -> io::Result<Box<dyn SharedHandle>> {
        // A handle keeps its sign when it is widened.
        let theirs = handle as i32 as isize as HANDLE;
        let mut ours: HANDLE = 0;
        // SAFETY: the process is the helper that this started, and `ours` is a place for one handle.
        // What `theirs` names there is the helper's choice, and only its copy comes here.
        check(unsafe {
            DuplicateHandle(
                self.process.as_raw_handle() as HANDLE,
                theirs,
                GetCurrentProcess(),
                &mut ours,
                0,
                0,
                DUPLICATE_SAME_ACCESS,
            )
        })?;
        // SAFETY: a new handle of this process that nothing else closes.
        let ours = unsafe { OwnedHandle::from_raw_handle(ours as RawHandle) };
        Ok(Box::new(Shared(ours)))
    }
}

impl Launch for BundleLauncher {
    fn launch(&self) -> io::Result<Connection> {
        // Held until the new one is there: never two at once.
        let mut last = self.last();
        if let Some(it) = &*last {
            // SAFETY: the handle is open.
            let ended =
                unsafe { WaitForSingleObject(it.process.as_raw_handle() as HANDLE, END_MS) };
            if ended != WAIT_OBJECT_0 {
                return Err(io::Error::other("the last browser does not end"));
            }
        }
        let install = check_install(&self.data_dir).map_err(io::Error::other)?;
        let (from_helper, their_out) = io::pipe()?;
        let (their_in, to_helper) = io::pipe()?;
        let theirs: [HANDLE; 2] = [
            their_in.as_raw_handle() as HANDLE,
            their_out.as_raw_handle() as HANDLE,
        ];
        for handle in theirs {
            // SAFETY: a handle that this function owns.
            check(unsafe {
                SetHandleInformation(handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT)
            })?;
        }
        // A path of Windows holds no quote.
        let mut command = OsString::from("\"");
        command.push(&install.helper_path);
        command.push(format!(
            "\" {IN_ARGUMENT}{} {OUT_ARGUMENT}{}",
            theirs[0], theirs[1]
        ));
        let running = start(
            &wide(install.helper_path.as_os_str()),
            &mut wide(&command),
            &wide(install.install_root.as_os_str()),
            &theirs,
        )?;
        // Ours of the helper's ends go now, so that each side hears when the other one is gone.
        drop((their_in, their_out));
        *last = Some(Started {
            process: running.process.clone(),
            version: install.version,
        });
        Ok(Connection {
            from_helper: Box::new(from_helper),
            to_helper: Box::new(to_helper),
            process: Box::new(running),
        })
    }

    fn wrong_protocol(&self, found: u32) {
        let last = self.last();
        if let Some(it) = &*last {
            tracing::warn!(found, "the helper of the bundle speaks another protocol");
            report_mismatch(&self.data_dir, &it.version);
        }
    }
}

fn start(
    program: &[u16],
    command: &mut [u16],
    directory: &[u16],
    handles: &[HANDLE; 2],
) -> io::Result<Running> {
    let environment = environment(std::env::vars_os());

    let mut size = 0;
    // SAFETY: with no list it only says how large one has to be, and fails as it says.
    unsafe { InitializeProcThreadAttributeList(std::ptr::null_mut(), 1, 0, &mut size) };
    // Of `usize`, so that it lies where a list may.
    let mut list = vec![0usize; size.div_ceil(size_of::<usize>())];
    let list = list.as_mut_ptr().cast();
    // SAFETY: the list has the size that was asked for.
    check(unsafe { InitializeProcThreadAttributeList(list, 1, 0, &mut size) })?;
    // SAFETY: the list was initialized, and `handles` outlives the process's creation.
    let updated = check(unsafe {
        UpdateProcThreadAttribute(
            list,
            0,
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST as usize,
            handles.as_ptr().cast(),
            size_of_val(handles),
            std::ptr::null_mut(),
            std::ptr::null(),
        )
    });

    // SAFETY: zero is a valid value of both.
    let mut startup: STARTUPINFOEXW = unsafe { std::mem::zeroed() };
    startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
    startup.lpAttributeList = list;
    // SAFETY: see above.
    let mut process: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let created = updated.and_then(|()| {
        // SAFETY: the strings and the environment end in zeros and outlive the call, the command may
        // be written to, and `startup` is as long as it says.
        check(unsafe {
            CreateProcessW(
                program.as_ptr(),
                command.as_mut_ptr(),
                std::ptr::null(),
                std::ptr::null(),
                1,
                CREATE_SUSPENDED | CREATE_UNICODE_ENVIRONMENT | EXTENDED_STARTUPINFO_PRESENT,
                environment.as_ptr().cast(),
                directory.as_ptr(),
                &startup.StartupInfo,
                &mut process,
            )
        })
    });
    // SAFETY: the list was initialized and is not used again.
    unsafe { DeleteProcThreadAttributeList(list) };
    created?;

    // SAFETY: both are new handles that nothing else closes.
    let (child, thread) = unsafe {
        (
            OwnedHandle::from_raw_handle(process.hProcess as RawHandle),
            OwnedHandle::from_raw_handle(process.hThread as RawHandle),
        )
    };
    let job = contain(process.hProcess).and_then(|job| {
        // SAFETY: the first thread of the process, which waits.
        if unsafe { ResumeThread(thread.as_raw_handle() as HANDLE) } == u32::MAX {
            return Err(io::Error::last_os_error());
        }
        Ok(job)
    });
    match job {
        Ok(job) => Ok(Running {
            _job: job,
            process: Arc::new(child),
        }),
        Err(error) => {
            // SAFETY: our own child, which has not run.
            unsafe { TerminateProcess(process.hProcess, 1) };
            Err(error)
        }
    }
}

/// Puts `process` into a job that ends when its handle closes. The handle is not inheritable, and the
/// job limits nothing else: Chromium puts its own processes into jobs inside this one.
fn contain(process: HANDLE) -> io::Result<OwnedHandle> {
    // SAFETY: no attributes and no name.
    let job = unsafe { CreateJobObjectW(std::ptr::null(), std::ptr::null()) };
    if job == 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: a new handle that nothing else closes.
    let owned = unsafe { OwnedHandle::from_raw_handle(job as RawHandle) };
    // SAFETY: zero is a valid value: no limit.
    let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = unsafe { std::mem::zeroed() };
    limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
    // SAFETY: the structure of this class, with its size.
    check(unsafe {
        SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            std::ptr::from_ref(&limits).cast(),
            size_of_val(&limits) as u32,
        )
    })?;
    // SAFETY: two handles that are open.
    check(unsafe { AssignProcessToJobObject(job, process) })?;
    Ok(owned)
}

/// The environment block of the helper: only what it needs, sorted as Windows wants it.
fn environment(variables: impl Iterator<Item = (OsString, OsString)>) -> Vec<u16> {
    let mut kept: Vec<(String, OsString)> = variables
        .filter_map(|(name, value)| Some((name.into_string().ok()?.to_uppercase(), value)))
        .filter(|(name, _)| VARIABLES.contains(&name.as_str()))
        .collect();
    let root = kept.iter().find(|(name, _)| name == "SYSTEMROOT");
    if let Some((_, root)) = root {
        let mut path = root.clone();
        path.push(r"\System32");
        kept.push(("PATH".to_owned(), path));
    }
    kept.sort();
    let mut block = Vec::new();
    for (name, value) in kept {
        block.extend(name.encode_utf16());
        block.push(u16::from(b'='));
        block.extend(value.encode_wide());
        block.push(0);
    }
    // An empty block is two zeros.
    if block.is_empty() {
        block.push(0);
    }
    block.push(0);
    block
}

fn wide(text: &OsStr) -> Vec<u16> {
    text.encode_wide().chain([0]).collect()
}

fn check(result: i32) -> io::Result<()> {
    if result == 0 {
        return Err(io::Error::last_os_error());
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use std::ffi::OsString;

    use super::environment;

    #[test]
    fn only_what_is_needed_reaches_the_helper() {
        let variables = [
            ("SystemRoot", r"C:\Windows"),
            ("PATH", r"C:\evil"),
            ("CHROME_LOG_FILE", r"C:\evil.log"),
            ("Temp", r"C:\t"),
        ];
        let variables = variables.map(|(name, value)| (name.into(), OsString::from(value)));
        let block = String::from_utf16(&environment(variables.into_iter())).unwrap();
        assert_eq!(
            block,
            "PATH=C:\\Windows\\System32\0SYSTEMROOT=C:\\Windows\0TEMP=C:\\t\0\0"
        );
    }
}
