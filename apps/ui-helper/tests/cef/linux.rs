//! What of the test is Linux's own: what `/proc` shows of a process, the socket of a helper, the
//! system that forbids user namespaces, and the pictures that go through memory.

use std::fs;
use std::io::Read;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt as _;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::Arc;
use std::time::{Duration, Instant};

use sixm_telemetry::VirtualClock;
use sixm_ui::{CssRect, CssSize, PageId, UiBackend as _, UiConfig, UiEvent};
use sixm_ui_cef::launch::{BundleLauncher, Pictures};
use sixm_ui_cef::wire::{self, FromHelper, NO_USER_NAMESPACES, PROTOCOL, ToHelper};
use sixm_ui_cef::{CefBackend, picture};

use crate::{PATIENCE, Packages, Part, TEST, next, page_of, wait_for};

/// The processes of CEF that show the sandbox. There is no GPU process to speak of without a graphics
/// card.
pub(crate) const KINDS: &[&str] = &["renderer"];

/// One process of the helper's program.
pub(crate) struct Seen {
    pub(crate) id: u32,
    /// `--type` of its command line, empty for the browser process.
    pub(crate) kind: String,
    /// What a utility process is for.
    pub(crate) service: String,
}

/// Every process whose program is `program`, but those that have ended.
pub(crate) fn processes(program: &Path) -> Vec<Seen> {
    let program = program.canonicalize().unwrap();
    let entries = fs::read_dir("/proc").unwrap().flatten();
    entries
        .filter_map(|entry| entry.file_name().to_str()?.parse::<u32>().ok())
        .filter_map(|id| {
            // A process that has ended has no program.
            let image = fs::read_link(format!("/proc/{id}/exe")).ok()?;
            if image != program {
                return None;
            }
            let command = fs::read_to_string(format!("/proc/{id}/cmdline")).ok()?;
            let kind = command
                .split(['\0', ' '])
                .find_map(|it| it.strip_prefix("--type="));
            let service = command
                .split(['\0', ' '])
                .find_map(|it| it.strip_prefix("--utility-sub-type="));
            Some(Seen {
                service: service.unwrap_or_default().to_owned(),
                id,
                kind: kind.unwrap_or_default().to_owned(),
            })
        })
        .collect()
}

fn status(id: u32, field: &str) -> String {
    let status = fs::read_to_string(format!("/proc/{id}/status")).unwrap();
    let value = status.lines().find_map(|it| it.strip_prefix(field));
    value
        .unwrap_or_default()
        .trim_start_matches(':')
        .trim()
        .to_owned()
}

/// What `/proc` shows of the sandbox from outside: a renderer has a filter of system calls that the
/// browser process has not, and namespaces of its own.
pub(crate) fn check_sandbox(seen: &[Seen]) {
    let namespace = |id: u32, name: &str| fs::read_link(format!("/proc/{id}/ns/{name}")).unwrap();
    let filters = |id: u32| status(id, "Seccomp_filters").parse::<u32>().unwrap();
    for process in seen {
        println!(
            "process {} `{}` {}: seccomp mode {}, {} filters, user namespace {}",
            process.id,
            process.kind,
            process.service,
            status(process.id, "Seccomp"),
            filters(process.id),
            namespace(process.id, "user").display(),
        );
    }
    let browser = seen.iter().find(|it| it.kind.is_empty()).unwrap().id;
    let renderers: Vec<_> = seen.iter().filter(|it| it.kind == "renderer").collect();
    assert!(!renderers.is_empty());
    for renderer in renderers {
        let id = renderer.id;
        assert_eq!(status(id, "Seccomp"), "2", "no filter of system calls");
        assert!(
            filters(id) > filters(browser),
            "only the filters it was born with"
        );
        assert_eq!(status(id, "NoNewPrivs"), "1");
        for name in ["user", "pid", "net"] {
            assert_ne!(
                namespace(id, name),
                namespace(browser, name),
                "the {name} namespace of the browser"
            );
        }
    }
}

/// Lets a child of this process have the descriptor, as far as it is up to the descriptor.
pub(crate) fn inheritable(file: &impl AsFd) {
    rustix::io::fcntl_setfd(file, rustix::io::FdFlags::empty()).unwrap();
}

pub(crate) fn kill(id: u32) {
    let id = rustix::process::Pid::from_raw(id.try_into().unwrap()).unwrap();
    rustix::process::kill_process(id, rustix::process::Signal::KILL).unwrap();
}

/// Starts the helper by hand with `argument` and says `start` to it: what it says, what it hears, and
/// the process.
pub(crate) fn helper_by_hand(
    program: &Path,
    argument: &str,
    start: &ToHelper,
) -> (Box<dyn Read + Send>, Box<dyn Send>, Child) {
    start_by_hand(Command::new(program).arg(argument), start)
}

fn start_by_hand(
    command: &mut Command,
    start: &ToHelper,
) -> (Box<dyn Read + Send>, Box<dyn Send>, Child) {
    let (ours, theirs) = UnixStream::pair().unwrap();
    let (memory, _mapped) = picture::create().unwrap();
    let helper = command
        .stdin(OwnedFd::from(theirs))
        .stdout(Stdio::null())
        .spawn()
        .unwrap();
    // Ours of its end stays in the command until that is dropped, which does not matter here.
    let frame = wire::frame(start, b"").unwrap();
    assert_eq!(
        picture::send(&ours, &frame, memory.as_fd()).unwrap(),
        frame.len()
    );
    (Box::new(ours.try_clone().unwrap()), Box::new(ours), helper)
}

/// Makes `unshare` fail for this process and its children, as a system does that lets no program of a
/// user make namespaces.
fn forbid_namespaces() -> std::io::Result<()> {
    let step = |code: u32, value: u32, yes: u8, no: u8| libc::sock_filter {
        code: code as u16,
        jt: yes,
        jf: no,
        k: value,
    };
    let mut filter = [
        step(libc::BPF_LD | libc::BPF_W | libc::BPF_ABS, 0, 0, 0),
        step(
            libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K,
            libc::SYS_unshare as u32,
            0,
            1,
        ),
        step(
            libc::BPF_RET | libc::BPF_K,
            libc::SECCOMP_RET_ERRNO | libc::EPERM as u32,
            0,
            0,
        ),
        step(libc::BPF_RET | libc::BPF_K, libc::SECCOMP_RET_ALLOW, 0, 0),
    ];
    let program = libc::sock_fprog {
        len: filter.len() as u16,
        filter: filter.as_mut_ptr(),
    };
    // SAFETY: numbers, and a program that lives until the call returns.
    let set = unsafe {
        libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) == 0
            && libc::syscall(
                libc::SYS_seccomp,
                libc::SECCOMP_SET_MODE_FILTER,
                0,
                &program,
            ) == 0
    };
    set.then_some(()).ok_or_else(std::io::Error::last_os_error)
}

/// The helper says that there are no user namespaces, and starts no browser.
fn is_refused(command: &mut Command) {
    let start = ToHelper::Start {
        protocol: PROTOCOL,
        log_severity: 99,
        max_fps: 60,
        adapter: 0,
    };
    let (mut from_helper, to_helper, mut helper) = start_by_hand(command, &start);
    let (hello, _): (FromHelper, _) = wire::read(&mut from_helper).unwrap();
    assert_eq!(hello, FromHelper::Hello { protocol: PROTOCOL });
    let (refusal, _): (FromHelper, _) = wire::read(&mut from_helper).unwrap();
    assert_eq!(
        refusal,
        FromHelper::Failed {
            page: 0,
            detail: NO_USER_NAMESPACES.to_owned(),
        }
    );
    drop((from_helper, to_helper));
    let end = Instant::now() + PATIENCE;
    while helper.try_wait().unwrap().is_none() {
        assert!(Instant::now() < end, "the helper stays");
        std::thread::sleep(Duration::from_millis(50));
    }
}

/// On a computer that forbids user namespaces, as it is: nothing is taken away by the test.
pub(crate) fn is_refused_by_the_system(program: &Path) {
    is_refused(&mut Command::new(program));
}

fn refuses_without_user_namespaces(program: &Path) {
    let mut command = Command::new(program);
    // SAFETY: two system calls between fork and exec.
    unsafe { command.pre_exec(forbid_namespaces) };
    is_refused(&mut command);
}

/// Runs the part of the sandbox again, with the test and its helper where PengVIn puts a program of a
/// mod that has no network: user and network namespaces of its own, and no new privileges. The
/// sandbox has to make its namespaces inside those.
fn runs_as_a_program_of_a_mod() {
    // SAFETY: they only answer numbers.
    let (user, group) = unsafe { (libc::geteuid(), libc::getegid()) };
    let maps = [
        ("/proc/self/setgroups", "deny".to_owned()),
        ("/proc/self/uid_map", format!("{user} {user} 1")),
        ("/proc/self/gid_map", format!("{group} {group} 1")),
    ];
    let mut test = Command::new(std::env::current_exe().unwrap());
    test.args(["--exact", TEST, "--nocapture"])
        .env("SIXM_CEF_NESTED", "1");
    // SAFETY: system calls on short paths between fork and exec, without allocating.
    unsafe {
        test.pre_exec(move || {
            if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                || libc::unshare(libc::CLONE_NEWUSER | libc::CLONE_NEWNET) != 0
            {
                return Err(std::io::Error::last_os_error());
            }
            maps.iter()
                .try_for_each(|(file, text)| fs::write(file, text))
        });
    }
    assert!(test.status().unwrap().success());
}

/// A helper with pages, and where its pictures come out.
fn started(data: &Path) -> (CefBackend, Pictures) {
    let launcher = BundleLauncher::new(data.to_owned());
    let pictures = launcher.pictures();
    let clock = Arc::new(VirtualClock::new(0, 0));
    let files = Arc::new(Packages::default());
    let mut backend = CefBackend::new(Arc::new(launcher), files, || Some(0), clock);
    backend.start(&UiConfig::default(), None).unwrap();
    next(&mut backend);
    (backend, pictures)
}

/// Loads the page of `resource` and lays it over a picture of this size.
fn shown(backend: &mut CefBackend, resource: &str, width: u16, height: u16) -> PageId {
    let size = CssSize::new(width.into(), height.into());
    backend.resize(size, 1.0).unwrap();
    let page = PageId::new(1);
    backend
        .create_page(page, &page_of(resource, &["close"]))
        .unwrap();
    wait_for("the page", || {
        let mut events = Vec::new();
        backend.drain_events(&mut events).unwrap();
        events.contains(&UiEvent::PageLoaded { page }).then_some(())
    });
    let full = CssRect::new(0.0, 0.0, width.into(), height.into());
    backend.set_visible(page, true, full, 0).unwrap();
    page
}

/// Waits for a picture of this size with these pixels, and gives its generation.
fn wait_for_pixels(
    pictures: &mut Pictures,
    size: (u32, u32),
    pixels: &[((usize, usize), [u8; 4])],
) -> u64 {
    let mut bytes = Vec::new();
    let mut last = None;
    let end = Instant::now() + PATIENCE;
    loop {
        if let Some(picture) = pictures.latest() {
            picture.copy_to(&mut bytes);
            let found: Vec<[u8; 4]> = pixels
                .iter()
                .filter(|_| (picture.width, picture.height) == size)
                .map(|((x, y), _)| {
                    let at = (y * picture.width as usize + x) * 4;
                    bytes[at..at + 4].try_into().unwrap()
                })
                .collect();
            if found.iter().eq(pixels.iter().map(|(_, it)| it)) {
                return picture.generation;
            }
            last = Some((picture.width, picture.height, found));
        }
        assert!(
            Instant::now() < end,
            "no picture of {size:?} {pixels:?}, but {last:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    }
}

/// What a page shows comes out of the memory as RGBA, changes with it and follows its size.
fn paints_through_memory(data: &Path) {
    let (mut backend, mut pictures) = started(data);
    let page = shown(&mut backend, "memory", 1280, 720);
    let ground = [10, 20, 30, 255];
    let first = wait_for_pixels(
        &mut pictures,
        (1280, 720),
        &[((5, 5), ground), ((900, 500), ground)],
    );
    backend.send_message(page, br#"{"kind":"box"}"#).unwrap();
    let boxed = [200, 100, 50, 255];
    let second = wait_for_pixels(
        &mut pictures,
        (1280, 720),
        &[((5, 5), boxed), ((900, 500), ground)],
    );
    assert!(second > first);
    backend.resize(CssSize::new(800.0, 600.0), 1.0).unwrap();
    let full = CssRect::new(0.0, 0.0, 800.0, 600.0);
    backend.set_visible(page, true, full, 0).unwrap();
    wait_for_pixels(
        &mut pictures,
        (800, 600),
        &[((5, 5), boxed), ((700, 500), ground)],
    );
    backend.shutdown().unwrap();
}

/// The mean, the 99th of a hundred and the longest of `times`.
fn spread(times: &mut [Duration]) -> String {
    times.sort();
    let Some(most) = times.last() else {
        return "none".to_owned();
    };
    let mean = times.iter().sum::<Duration>() / times.len() as u32;
    let high = times[times.len() * 99 / 100];
    format!("mean {mean:?}, p99 {high:?}, most {most:?}")
}

/// What a picture costs, on both sides, with a page that changes all of itself or a small part of it
/// at every frame. About a minute, only when asked for.
fn measures(data: &Path, program: &Path) {
    if std::env::var_os("SIXM_CEF_MEASURE").is_none() {
        println!("skipped: SIXM_CEF_MEASURE is not set");
        return;
    }
    for (resource, what) in [
        ("whole", "all of the page changes"),
        ("part", "a small part changes"),
    ] {
        for (width, height) in [(1920u16, 1080u16), (2560, 1440)] {
            let (mut backend, mut pictures) = started(data);
            shown(&mut backend, resource, width, height);
            std::thread::sleep(Duration::from_secs(2));
            let mut bytes = Vec::new();
            let (mut looks, mut copies, mut last) = (Vec::new(), Vec::new(), 0);
            let end = Instant::now() + Duration::from_secs(14);
            while Instant::now() < end {
                let started = Instant::now();
                let picture = pictures.latest();
                looks.push(started.elapsed());
                if let Some(picture) = picture
                    && picture.generation != last
                {
                    last = picture.generation;
                    // As much as an upload of the whole picture reads.
                    let started = Instant::now();
                    picture.copy_to(&mut bytes);
                    copies.push(started.elapsed());
                }
                std::thread::sleep(Duration::from_millis(16));
            }
            backend.shutdown().unwrap();
            println!(
                "{width}x{height}, {what}: {} new pictures in {} frames; looking: {}; copying one: {}",
                copies.len(),
                looks.len(),
                spread(&mut looks),
                spread(&mut copies),
            );
            let log =
                fs::read_to_string(data.join("logs").join("requests.log")).unwrap_or_default();
            for line in log
                .lines()
                .filter(|it| it.contains("painted"))
                .rev()
                .take(3)
            {
                println!("  the helper: {line}");
            }
            wait_for("the end of the helper", || {
                processes(program).is_empty().then_some(())
            });
        }
    }
}

/// The parts that only Linux has.
pub(crate) fn more_parts<'a>(data: &'a Path, program: &'a Path) -> Vec<Part<'a>> {
    vec![
        (
            "no user namespaces",
            Box::new(move || refuses_without_user_namespaces(program)),
        ),
        ("a program of a mod", Box::new(runs_as_a_program_of_a_mod)),
        ("pictures", Box::new(move || paints_through_memory(data))),
        ("measure", Box::new(move || measures(data, program))),
    ]
}
