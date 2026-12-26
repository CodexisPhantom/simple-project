//! Proof for #538 part 5: does a Windows program under Wine or Proton reach a native program over the
//! host's loopback, and do both see one file of `/dev/shm` as the same memory, atomics included?
//!
//! `proof host <command..>` is the native side. It runs the command with the file and the port added,
//! which is the Windows side. The pictures go through the real `picture::Writer` and `Reader`.

#[path = "../../crates/adapters/ui-cef/src/picture.rs"]
#[allow(dead_code)]
mod picture;

use std::fs::{File, OpenOptions};
use std::io::{BufRead as _, BufReader, Write as _};
use std::net::{TcpListener, TcpStream};
use std::ptr::NonNull;
use std::sync::atomic::{AtomicU32, AtomicU64, Ordering};
use std::time::{Duration, Instant};

const WIDTH: u32 = 1920;
const HEIGHT: u32 = 1080;
const PIXELS: u32 = WIDTH * HEIGHT;
/// Words in the header of the pictures that the protocol does not use.
const COUNTER_AT: usize = 1024;
const STOP_AT: usize = 2048;
const ADDS: u64 = 20_000_000;
#[cfg(target_os = "linux")]
const RUN: Duration = Duration::from_secs(10);

/// Maps the whole file for reading and writing. It stays mapped to the end of the process.
#[cfg(windows)]
fn map(file: &File, _length: usize) -> NonNull<u8> {
    use std::ffi::c_void;
    use std::os::windows::io::AsRawHandle as _;
    unsafe extern "system" {
        fn CreateFileMappingW(
            file: *mut c_void,
            security: *const c_void,
            protect: u32,
            size_high: u32,
            size_low: u32,
            name: *const u16,
        ) -> *mut c_void;
        fn MapViewOfFile(
            mapping: *mut c_void,
            access: u32,
            offset_high: u32,
            offset_low: u32,
            bytes: usize,
        ) -> *mut c_void;
    }
    const PAGE_READWRITE: u32 = 4;
    const FILE_MAP_WRITE_AND_READ: u32 = 6;
    // SAFETY: an open file, and no other pointers.
    let mapping = unsafe {
        CreateFileMappingW(
            file.as_raw_handle(),
            std::ptr::null(),
            PAGE_READWRITE,
            0,
            0,
            std::ptr::null(),
        )
    };
    assert!(!mapping.is_null(), "{}", std::io::Error::last_os_error());
    // SAFETY: the mapping that was just made, all of it.
    let start = unsafe { MapViewOfFile(mapping, FILE_MAP_WRITE_AND_READ, 0, 0, 0) };
    NonNull::new(start.cast()).expect("a view")
}

#[cfg(target_os = "linux")]
fn map(file: &File, length: usize) -> NonNull<u8> {
    use rustix::mm::{MapFlags, ProtFlags, mmap};
    let prot = ProtFlags::READ | ProtFlags::WRITE;
    // SAFETY: a new mapping, where the system chooses, of a file of this length.
    let start = unsafe {
        mmap(
            std::ptr::null_mut(),
            length,
            prot,
            MapFlags::SHARED,
            file,
            0,
        )
    };
    NonNull::new(start.expect("mmap").cast()).expect("an address")
}

fn memory(start: NonNull<u8>) -> picture::Memory {
    // SAFETY: a mapping is aligned to a page, long enough, and never unmapped.
    unsafe { picture::Memory::new(start, PIXELS, Box::new(())) }
}

fn counter(start: NonNull<u8>) -> &'static AtomicU64 {
    // SAFETY: an aligned word of the mapping, which is never unmapped.
    unsafe { start.add(COUNTER_AT).cast().as_ref() }
}

fn stop(start: NonNull<u8>) -> &'static AtomicU32 {
    // SAFETY: as above.
    unsafe { start.add(STOP_AT).cast().as_ref() }
}

/// Both sides add to one word at the same time: an add that is lost shows at the end.
fn add(start: NonNull<u8>) -> Duration {
    let counter = counter(start);
    let began = Instant::now();
    for _ in 0..ADDS {
        counter.fetch_add(1, Ordering::SeqCst);
    }
    began.elapsed()
}

/// Whether every pixel of the RGBA picture is the one of this generation: B, G, R, A of the writer
/// were the four bytes of the number.
fn is_whole(rgba: &[u8], generation: u64) -> bool {
    let [b, g, r, a] = (generation as u32).to_le_bytes();
    rgba.as_chunks::<4>().0.iter().all(|it| *it == [r, g, b, a])
}

fn lines(stream: &TcpStream) -> impl FnMut() -> String + use<> {
    let mut reader = BufReader::new(stream.try_clone().expect("a second handle"));
    move || {
        let mut line = String::new();
        reader.read_line(&mut line).expect("a line");
        line.trim().to_owned()
    }
}

/// The side of the game: the one that reads.
fn client(path: &str, port: u16) {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).expect("the host's loopback");
    stream.set_nodelay(true).expect("no delay");
    let mut line = lines(&stream);
    println!("loopback: connected to 127.0.0.1:{port}");
    // What says in the log where this side ran: in Steam's container, or plainly under Wine.
    #[cfg(windows)]
    println!(
        "pressure-vessel: {}",
        std::path::Path::new(r"Z:\run\pressure-vessel").exists()
    );
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .open(path)
        .expect("the file of /dev/shm");
    let length = picture::length(PIXELS);
    assert_eq!(file.metadata().expect("its size").len(), length as u64);
    let start = map(&file, length);
    println!("shm: mapped {path}");
    let mut reader = picture::Reader::new(memory(start));
    writeln!(stream, "ready").expect("send");
    assert_eq!(line(), "go");
    let took = add(start);
    println!("atomics: added {ADDS} in {took:?}");
    writeln!(stream, "added").expect("send");

    let (mut bytes, mut last, mut seen, mut torn, mut backwards) =
        (Vec::new(), 0, 0u32, 0u32, 0u32);
    let mut copies = Duration::ZERO;
    while stop(start).load(Ordering::Acquire) == 0 {
        let Some(picture) = reader.latest() else {
            continue;
        };
        if picture.generation == last {
            continue;
        }
        backwards += u32::from(picture.generation < last);
        last = picture.generation;
        seen += 1;
        let began = Instant::now();
        picture.copy_to(&mut bytes);
        copies += began.elapsed();
        torn += u32::from(!is_whole(&bytes, last));
        // While the reader holds a picture, the writer goes on: it must not touch this one.
        picture.copy_to(&mut bytes);
        torn += u32::from(!is_whole(&bytes, last));
    }
    let mean = copies / seen.max(1);
    println!(
        "pictures: {seen} read, the last is number {last}, {torn} torn, {backwards} older than the one before, copy {mean:?} each"
    );
    writeln!(stream, "read {seen} {torn} {backwards}").expect("send");
}

/// The native side: the file, the socket and the writer, and the Windows side as its child.
#[cfg(target_os = "linux")]
fn host(command: &[String]) {
    let name = format!("sixm-proof-{}", std::process::id());
    let path = format!("/dev/shm/{name}");
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create_new(true)
        .open(&path)
        .expect("a file in /dev/shm");
    let length = picture::length(PIXELS);
    file.set_len(length as u64).expect("its size");
    let start = map(&file, length);
    let listener = TcpListener::bind(("127.0.0.1", 0)).expect("a port");
    let port = listener.local_addr().expect("its number").port();
    // A native child takes the path as it is, a Windows one through the drive of the host.
    let is_native = command[0].ends_with("/proof");
    let theirs = match is_native {
        true => path.clone(),
        false => format!("Z:\\dev\\shm\\{name}"),
    };
    let mut child = std::process::Command::new(&command[0])
        .args(&command[1..])
        .args([theirs, port.to_string()])
        .spawn()
        .expect("the other side");
    listener.set_nonblocking(true).expect("nonblocking");
    let end = Instant::now() + Duration::from_secs(300);
    let stream = loop {
        if let Ok((stream, _)) = listener.accept() {
            break stream;
        }
        let ended = child.try_wait().expect("the child");
        assert!(
            ended.is_none() && Instant::now() < end,
            "no connection: {ended:?}"
        );
        std::thread::sleep(Duration::from_millis(20));
    };
    stream.set_nonblocking(false).expect("blocking");
    stream.set_nodelay(true).expect("no delay");
    stream
        .set_read_timeout(Some(Duration::from_secs(120)))
        .expect("a limit");
    let mut stream_in = lines(&stream);
    let mut stream = stream;
    assert_eq!(stream_in(), "ready");
    let mut writer = picture::Writer::new(memory(start));
    writeln!(stream, "go").expect("send");
    let took = add(start);
    assert_eq!(stream_in(), "added");
    let sum = counter(start).load(Ordering::SeqCst);
    println!("atomics: {sum} of {} after both, {took:?} here", 2 * ADDS);

    let whole = picture::Rect {
        x: 0,
        y: 0,
        width: WIDTH as i32,
        height: HEIGHT as i32,
    };
    let mut bgra = vec![0; PIXELS as usize * 4];
    let (began, mut made) = (Instant::now(), 0u32);
    while began.elapsed() < RUN {
        made += 1;
        for pixel in bgra.as_chunks_mut::<4>().0 {
            *pixel = made.to_le_bytes();
        }
        assert!(writer.publish(&bgra, WIDTH, HEIGHT, &[whole]));
    }
    stop(start).store(1, Ordering::Release);
    let said = stream_in();
    let status = child.wait().expect("the child");
    std::fs::remove_file(&path).expect("remove the file");
    let numbers: Vec<u32> = said
        .split_whitespace()
        .skip(1)
        .map(|it| it.parse().expect("a number"))
        .collect();
    println!("pictures: {made} written");
    assert!(status.success(), "{status}");
    assert_eq!(
        sum,
        2 * ADDS,
        "adds were lost: the two do not see one memory"
    );
    assert!(numbers[0] > 100, "too few pictures to say anything");
    assert_eq!(numbers[1..], [0, 0], "torn or old pictures");
    println!("PASS");
}

fn main() {
    // The check can fail: one pixel of another generation is torn.
    assert!(is_whole(&[0, 0, 1, 0, 0, 0, 1, 0], 1) && !is_whole(&[0, 0, 1, 0, 0, 0, 2, 0], 1));
    let args: Vec<String> = std::env::args().skip(1).collect();
    #[cfg(target_os = "linux")]
    if args.first().is_some_and(|it| it == "host") {
        return host(&args[1..]);
    }
    let [path, port] = &args[..] else {
        panic!("proof host <command..>, or proof <file> <port>");
    };
    client(path, port.parse().expect("a port"));
}
