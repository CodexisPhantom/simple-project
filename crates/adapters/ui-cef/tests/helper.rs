//! The game's side of the channel against a helper that is a thread of this test: one that works, and
//! ones that die, hang, talk nonsense or do not listen.

use std::io::{self, PipeReader, PipeWriter, Write as _};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, OnceLock};
use std::time::Duration;

use sixm_telemetry::{Clock, VirtualClock};
use sixm_ui::{
    CallbackName, CssRect, PageDescriptor, PageFailure, PageId, TextureToken, UiBackend, UiConfig,
    UiEvent, UiInput, UiNotice, UiService, UiState,
};
use sixm_ui_cef::wire::{self, FromHelper, MAX_BODY, NO_SANDBOX, PROTOCOL, ToHelper};
use sixm_ui_cef::{CefBackend, Connection, Files, HelperProcess, Launch, SharedHandle};

/// The helper's end of the channel.
struct Fake {
    from_game: PipeReader,
    to_game: PipeWriter,
    /// Disconnects when the game ends the helper.
    killed: Receiver<()>,
}

impl Fake {
    fn say(&mut self, message: FromHelper) {
        self.say_with(message, b"");
    }

    fn say_with(&mut self, message: FromHelper, body: &[u8]) {
        wire::write(&mut self.to_game, &message, body).unwrap();
    }

    fn hear(&mut self) -> (ToHelper, Vec<u8>) {
        wire::read(&mut self.from_game).unwrap()
    }

    /// Says what every helper says when all is well.
    fn start(&mut self) {
        let (start, _) = self.hear();
        assert!(matches!(
            start,
            ToHelper::Start {
                protocol: PROTOCOL,
                ..
            }
        ));
        self.say(FromHelper::Hello { protocol: PROTOCOL });
        self.say(FromHelper::Loaded { page: 0 });
    }

    fn wait_to_be_killed(&self) {
        // Nothing is ever sent: this returns when the other end is dropped.
        let _ = self.killed.recv_timeout(Duration::from_secs(10));
    }
}

type Script = dyn Fn(Fake, usize) + Send + Sync;

/// The handles of the game that are open.
type Handles = Arc<Mutex<Vec<u32>>>;

struct Launcher {
    script: Arc<Script>,
    launched: AtomicUsize,
    open: Handles,
    /// The other protocols that a helper was heard to speak.
    wrong: Arc<Mutex<Vec<u32>>>,
}

/// A helper's process. Its handle 40 is the game's 1040.
struct FakeProcess {
    /// Held to be dropped.
    _alive: Sender<()>,
    open: Handles,
}

impl HelperProcess for FakeProcess {
    fn duplicate(&self, handle: u32) -> io::Result<Box<dyn SharedHandle>> {
        let ours = handle + 1000;
        self.open.lock().unwrap().push(ours);
        Ok(Box::new(FakeHandle(ours, self.open.clone())))
    }
}

struct FakeHandle(u32, Handles);

impl SharedHandle for FakeHandle {
    fn value(&self) -> u32 {
        self.0
    }
}

impl Drop for FakeHandle {
    fn drop(&mut self) {
        let mut open = self.1.lock().unwrap();
        let at = open
            .iter()
            .position(|it| *it == self.0)
            .expect("closed twice");
        open.remove(at);
    }
}

impl Launch for Launcher {
    fn wrong_protocol(&self, found: u32) {
        self.wrong.lock().unwrap().push(found);
    }

    fn launch(&self) -> io::Result<Connection> {
        let (from_game, to_helper) = io::pipe()?;
        let (from_helper, to_game) = io::pipe()?;
        let (alive, killed) = mpsc::channel::<()>();
        let fake = Fake {
            from_game,
            to_game,
            killed,
        };
        let script = self.script.clone();
        let number = self.launched.fetch_add(1, Ordering::SeqCst);
        std::thread::spawn(move || script(fake, number));
        Ok(Connection {
            from_helper: Box::new(from_helper),
            to_helper: Box::new(to_helper),
            process: Box::new(FakeProcess {
                _alive: alive,
                open: self.open.clone(),
            }),
        })
    }
}

/// `big.bin` is longer than two frames take.
struct Package;

impl Files for Package {
    fn read(&self, resource: &str, path: &str) -> Option<Vec<u8>> {
        assert_eq!(resource, "hud");
        match path {
            "index.html" => Some(b"<p>hud</p>".to_vec()),
            "big.bin" => Some((0..MAX_BODY * 2 + 5).map(|it| it as u8).collect()),
            "huge.bin" => Some(vec![0; MAX_BODY * 64]),
            // There, and not declared.
            _ => Some(b"secret".to_vec()),
        }
    }
}

fn descriptor() -> PageDescriptor {
    let callbacks = vec![CallbackName::new("close").unwrap()];
    let files = vec!["big.bin".to_owned(), "huge.bin".to_owned()];
    PageDescriptor::new("hud", "index.html", files, callbacks, false).unwrap()
}

fn backend(
    script: impl Fn(Fake, usize) + Send + Sync + 'static,
) -> (CefBackend, Arc<VirtualClock>) {
    backend_with(script, Handles::default())
}

fn backend_with(
    script: impl Fn(Fake, usize) + Send + Sync + 'static,
    open: Handles,
) -> (CefBackend, Arc<VirtualClock>) {
    let launcher = Launcher {
        script: Arc::new(script),
        launched: AtomicUsize::new(0),
        open,
        wrong: Arc::default(),
    };
    backend_of(launcher)
}

fn backend_of(launcher: Launcher) -> (CefBackend, Arc<VirtualClock>) {
    let clock = Arc::new(VirtualClock::new(0, 0));
    let shared: Arc<dyn Clock> = clock.clone();
    let backend = CefBackend::new(Arc::new(launcher), Arc::new(Package), || Some(0), shared);
    (backend, clock)
}

/// Looks every millisecond until there is an event.
fn next(backend: &mut CefBackend) -> Vec<UiEvent> {
    let mut events = Vec::new();
    for _ in 0..5_000 {
        backend.drain_events(&mut events).unwrap();
        if !events.is_empty() {
            return events;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("no event");
}

const LOADED: UiEvent = UiEvent::PageLoaded { page: PageId::HOST };
const CRASHED: UiEvent = UiEvent::Crashed { page: PageId::HOST };

fn started(
    script: impl Fn(Fake, usize) + Send + Sync + 'static,
) -> (CefBackend, Arc<VirtualClock>) {
    let (mut backend, clock) = backend(script);
    backend.start(&UiConfig::default(), None).unwrap();
    assert_eq!(next(&mut backend), [LOADED]);
    (backend, clock)
}

/// Looks until there are `count` events: a helper that dies at once says so with its first look.
fn collect(backend: &mut CefBackend, count: usize) -> Vec<UiEvent> {
    let mut events = Vec::new();
    while events.len() < count {
        events.extend(next(backend));
    }
    events
}

fn load_error(why: &str) -> UiEvent {
    UiEvent::PageFailed {
        page: PageId::HOST,
        reason: PageFailure::LoadError(why.to_owned()),
    }
}

fn failed_to_start(events: &[UiEvent]) -> bool {
    matches!(
        events,
        [UiEvent::PageFailed {
            page: PageId::HOST,
            reason: PageFailure::LoadError(_)
        }]
    )
}

/// The file the helper asked for, or `None` when the game says there is none.
fn receive(fake: &mut Fake, wanted: u32) -> Option<Vec<u8>> {
    let mut file = Vec::new();
    loop {
        let (header, body) = fake.hear();
        let ToHelper::File {
            request,
            found,
            more,
        } = header
        else {
            panic!("{header:?}");
        };
        assert_eq!(request, wanted);
        file.extend(body);
        if !more {
            return found.then_some(file);
        }
    }
}

#[test]
fn a_page_gets_its_declared_files_and_its_answer() {
    let (done, finished) = mpsc::channel();
    let done: std::sync::Mutex<Sender<()>> = std::sync::Mutex::new(done);
    let (mut backend, _) = started(move |mut fake, _| {
        fake.start();
        let (create, _) = fake.hear();
        assert!(
            matches!(create, ToHelper::Create { page: 1, .. }),
            "{create:?}"
        );
        let ask = |fake: &mut Fake, request, page, path: &str| {
            let path = path.to_owned();
            fake.say(FromHelper::File {
                request,
                page,
                path,
            });
            receive(fake, request)
        };
        assert_eq!(ask(&mut fake, 1, 1, "index.html").unwrap(), b"<p>hud</p>");
        let big = ask(&mut fake, 2, 1, "big.bin").unwrap();
        assert_eq!(big.len(), MAX_BODY * 2 + 5);
        assert_eq!(big.last(), Some(&((MAX_BODY * 2 + 4) as u8)));
        assert_eq!(ask(&mut fake, 3, 1, "server.lua"), None);
        assert_eq!(ask(&mut fake, 4, 1, "../index.html"), None);
        // No page with this number.
        assert_eq!(ask(&mut fake, 5, 2, "index.html"), None);
        let callback = |request, name: &str| FromHelper::Callback {
            request,
            page: 1,
            name: name.to_owned(),
        };
        // A name that is none is the page's mistake, and is answered to the page.
        fake.say_with(callback(6, "no name"), b"{}");
        let (header, body) = fake.hear();
        assert_eq!(
            header,
            ToHelper::Reply {
                page: 1,
                request: 6
            }
        );
        assert!(
            String::from_utf8(body)
                .unwrap()
                .contains("unknown_callback")
        );
        fake.say_with(callback(7, "close"), b"{}");
        let (header, body) = fake.hear();
        assert_eq!(
            header,
            ToHelper::Reply {
                page: 1,
                request: 7
            }
        );
        assert_eq!(body, b"done");
        done.lock().unwrap().send(()).unwrap();
        fake.wait_to_be_killed();
    });
    backend.create_page(PageId::new(1), &descriptor()).unwrap();
    let events = next(&mut backend);
    let [UiEvent::Callback { seq: 7, name, .. }] = events.as_slice() else {
        panic!("{events:?}");
    };
    assert_eq!(name.as_str(), "close");
    backend.reply(PageId::new(1), 7, b"done").unwrap();
    finished.recv_timeout(Duration::from_secs(5)).unwrap();
}

fn painted(texture: u64, handle: u32, number: u32, after: u32) -> FromHelper {
    FromHelper::Painted {
        texture,
        handle,
        number,
        after,
    }
}

/// The token, the handle and the number of the one picture of the view.
fn picture(events: &[UiEvent]) -> (TextureToken, u32, u32) {
    let [
        UiEvent::Painted {
            page: PageId::HOST,
            paint,
        },
    ] = events
    else {
        panic!("{events:?}");
    };
    (paint.texture, paint.handle, paint.number)
}

/// A helper that says what the test hands it, and tells the test what it hears.
fn puppet() -> (
    Sender<FromHelper>,
    Receiver<ToHelper>,
    impl Fn(Fake, usize) + Send + Sync + 'static,
) {
    let (say, to_say) = mpsc::channel::<FromHelper>();
    let (heard, was_heard) = mpsc::channel();
    let ends = Mutex::new(Some((to_say, heard)));
    let script = move |mut fake: Fake, launched| {
        fake.start();
        let Some((to_say, heard)) = (launched == 0)
            .then(|| ends.lock().unwrap().take())
            .flatten()
        else {
            return fake.wait_to_be_killed();
        };
        let Fake {
            mut from_game,
            mut to_game,
            killed,
        } = fake;
        std::thread::spawn(move || {
            while let Ok((said, _)) = wire::read::<ToHelper>(&mut from_game) {
                if heard.send(said).is_err() {
                    break;
                }
            }
        });
        for message in to_say {
            wire::write(&mut to_game, &message, b"").unwrap();
        }
        let _ = killed.recv_timeout(Duration::from_secs(10));
    };
    (say, was_heard, script)
}

fn hear(heard: &Receiver<ToHelper>) -> ToHelper {
    heard.recv_timeout(Duration::from_secs(5)).unwrap()
}

#[test]
fn a_texture_of_the_helper_is_opened_once_and_given_back_by_its_number() {
    let (say, heard, script) = puppet();
    let open = Handles::default();
    let (mut backend, _) = backend_with(script, open.clone());
    backend.start(&UiConfig::default(), None).unwrap();
    assert_eq!(next(&mut backend), [LOADED]);

    say.send(painted(1, 40, 1, 0)).unwrap();
    let (first, handle, number) = picture(&next(&mut backend));
    assert_eq!((handle, number), (1040, 1));
    backend.release_texture(first).unwrap();
    assert_eq!(hear(&heard), ToHelper::Release { texture: 1 });
    // The same texture again: its handle stays, and its number here.
    say.send(painted(1, 40, 2, 0)).unwrap();
    assert_eq!(picture(&next(&mut backend)), (first, 1040, 2));
    assert_eq!(*open.lock().unwrap(), [1040]);

    // The helper has a new one in its place. The game still has the old one.
    say.send(FromHelper::Dropped { texture: 1 }).unwrap();
    say.send(painted(2, 41, 3, 0)).unwrap();
    let (second, handle, _) = picture(&next(&mut backend));
    assert_ne!(second, first);
    assert_eq!(handle, 1041);
    assert_eq!(hear(&heard), ToHelper::Release { texture: 1 });
    assert_eq!(*open.lock().unwrap(), [1040, 1041]);
    // Given back, it is closed, and the helper is not told a second time.
    backend.release_texture(first).unwrap();
    assert_eq!(*open.lock().unwrap(), [1041]);
    backend.release_texture(first).unwrap();
    backend.release_texture(second).unwrap();
    assert_eq!(hear(&heard), ToHelper::Release { texture: 2 });
}

#[test]
fn a_helper_that_paints_what_it_may_not_is_ended() {
    let cases: [&[FromHelper]; 3] = [
        // The host takes 0 for its own test picture.
        &[painted(1, 0, 1, 0)],
        // Into the texture that the game has.
        &[painted(1, 40, 1, 0), painted(1, 40, 2, 0)],
        &[
            painted(1, 40, 1, 0),
            painted(2, 41, 2, 0),
            painted(3, 42, 3, 0),
        ],
    ];
    for case in cases {
        let (say, _heard, script) = puppet();
        let open = Handles::default();
        let (mut backend, _) = backend_with(script, open.clone());
        backend.start(&UiConfig::default(), None).unwrap();
        assert_eq!(next(&mut backend), [LOADED]);
        for message in case {
            say.send(message.clone()).unwrap();
        }
        let mut events = Vec::new();
        while events.last() != Some(&CRASHED) {
            events.extend(next(&mut backend));
        }
        for event in events {
            if let UiEvent::Painted { paint, .. } = event {
                assert_ne!(paint.handle, 1000);
                backend.release_texture(paint.texture).unwrap();
            }
        }
        assert_eq!(*open.lock().unwrap(), [0u32; 0], "{case:?}");
    }
}

#[test]
fn a_picture_from_before_the_page_was_shown_is_not_drawn() {
    let (say, heard, script) = puppet();
    let (mut backend, _) = backend_with(script, Handles::default());
    backend.start(&UiConfig::default(), None).unwrap();
    assert_eq!(next(&mut backend), [LOADED]);
    let hud = PageId::new(1);
    backend.create_page(hud, &descriptor()).unwrap();
    let area = CssRect::new(0.0, 0.0, 100.0, 100.0);
    backend.set_visible(hud, true, area, 0).unwrap();
    assert!(matches!(hear(&heard), ToHelper::Create { .. }));
    assert!(matches!(hear(&heard), ToHelper::Show { .. }));
    // Painted before the helper had heard of it: it goes back at once.
    say.send(painted(1, 40, 1, 0)).unwrap();
    say.send(painted(1, 40, 2, 1)).unwrap();
    assert_eq!(picture(&next(&mut backend)).2, 2);
    assert_eq!(hear(&heard), ToHelper::Release { texture: 1 });
}

#[test]
fn the_textures_of_a_helper_that_ended_close_when_the_game_gives_them_back() {
    let (say, _heard, script) = puppet();
    let open = Handles::default();
    let (mut backend, _) = backend_with(script, open.clone());
    backend.start(&UiConfig::default(), None).unwrap();
    assert_eq!(next(&mut backend), [LOADED]);
    say.send(painted(1, 40, 1, 0)).unwrap();
    say.send(painted(2, 41, 2, 0)).unwrap();
    let mut events = Vec::new();
    while events.len() < 2 {
        events.extend(next(&mut backend));
    }
    let UiEvent::Painted { paint: first, .. } = events[0].clone() else {
        panic!("{events:?}");
    };
    backend.release_texture(first.texture).unwrap();
    // Ends the helper. The one that the game has stays open.
    say.send(FromHelper::Hello { protocol: PROTOCOL }).unwrap();
    assert_eq!(next(&mut backend), [CRASHED]);
    assert_eq!(*open.lock().unwrap(), [1041]);
    backend.start(&UiConfig::default(), None).unwrap();
    assert_eq!(next(&mut backend), [LOADED]);
    let UiEvent::Painted { paint: second, .. } = events[1].clone() else {
        panic!("{events:?}");
    };
    backend.release_texture(second.texture).unwrap();
    assert_eq!(*open.lock().unwrap(), [0u32; 0]);
}

#[test]
fn every_picture_that_the_browser_painted_on_the_cpu_is_told_of() {
    let (say, _heard, script) = puppet();
    let (mut backend, _) = backend_with(script, Handles::default());
    backend.start(&UiConfig::default(), None).unwrap();
    assert_eq!(next(&mut backend), [LOADED]);
    say.send(FromHelper::CpuPaint { page: 0 }).unwrap();
    say.send(FromHelper::CpuPaint { page: 0 }).unwrap();
    let dropped = UiEvent::CpuPaintDropped { page: PageId::HOST };
    assert_eq!(collect(&mut backend, 2), [dropped.clone(), dropped]);
}

#[test]
fn only_the_focused_page_gets_input_and_renews_the_focus() {
    let (heard, was_heard) = mpsc::channel();
    let heard = std::sync::Mutex::new(heard);
    let (mut backend, _) = started(move |mut fake, _| {
        fake.start();
        let (create, _) = fake.hear();
        assert!(matches!(create, ToHelper::Create { .. }), "{create:?}");
        let (focus, _) = fake.hear();
        assert_eq!(focus, ToHelper::Focus { page: 1 });
        // Of a page that has no focus, and of the one that has.
        fake.say(FromHelper::Renewed { page: 2 });
        fake.say(FromHelper::Renewed { page: 1 });
        let heard = heard.lock().unwrap();
        heard.send(fake.hear().0).unwrap();
        heard.send(fake.hear().0).unwrap();
        // Comes too late.
        fake.say(FromHelper::Renewed { page: 1 });
        fake.say(FromHelper::Crashed { page: 1 });
        fake.wait_to_be_killed();
    });
    let (hud, other) = (PageId::new(1), PageId::new(2));
    let input = UiInput::Key {
        code: 0x41,
        down: true,
    };
    backend.create_page(hud, &descriptor()).unwrap();
    // Nobody has the focus yet.
    backend.send_input(hud, input.clone()).unwrap();
    backend.set_focus(Some(hud)).unwrap();
    assert_eq!(next(&mut backend), [UiEvent::FocusRenewed { page: hud }]);
    backend.send_input(other, input.clone()).unwrap();
    backend.send_input(hud, input.clone()).unwrap();
    backend.set_focus(None).unwrap();
    backend.send_input(hud, input.clone()).unwrap();
    let said = [(); 2].map(|()| was_heard.recv_timeout(Duration::from_secs(5)).unwrap());
    assert_eq!(
        said,
        [
            ToHelper::Input { page: 1, input },
            ToHelper::Focus { page: 0 }
        ]
    );
    assert_eq!(next(&mut backend), [UiEvent::Crashed { page: hud }]);
}

#[test]
fn no_helper_starts_before_the_adapter_of_the_game_is_known() {
    static ADAPTER: OnceLock<u64> = OnceLock::new();
    let (heard, was_heard) = mpsc::channel();
    let heard = std::sync::Mutex::new(heard);
    let launcher = Arc::new(Launcher {
        script: Arc::new(move |mut fake: Fake, _| {
            heard.lock().unwrap().send(fake.hear().0).unwrap()
        }),
        launched: AtomicUsize::new(0),
        open: Handles::default(),
        wrong: Arc::default(),
    });
    let clock = Arc::new(VirtualClock::new(0, 0));
    let adapter = || ADAPTER.get().copied();
    let mut backend = CefBackend::new(launcher.clone(), Arc::new(Package), adapter, clock);
    backend.start(&UiConfig::default(), None).unwrap();
    std::thread::sleep(Duration::from_millis(100));
    assert_eq!(launcher.launched.load(Ordering::SeqCst), 0);

    let known = 0xffff_ffff_0000_0007;
    ADAPTER.set(known).unwrap();
    let said = was_heard.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(
        matches!(said, ToHelper::Start { adapter, .. } if adapter == known),
        "{said:?}"
    );
}

#[test]
fn a_reply_that_is_too_long_is_refused_and_the_next_message_arrives() {
    let (heard, was_heard) = mpsc::channel();
    let heard = std::sync::Mutex::new(heard);
    let (mut backend, _) = started(move |mut fake, _| {
        fake.start();
        fake.hear();
        let callback = FromHelper::Callback {
            request: 7,
            page: 1,
            name: "close".to_owned(),
        };
        fake.say_with(callback, b"{}");
        heard.lock().unwrap().send(fake.hear().0).unwrap();
        fake.wait_to_be_killed();
    });
    backend.create_page(PageId::new(1), &descriptor()).unwrap();
    next(&mut backend);
    let too_long = vec![b' '; MAX_BODY + 1];
    assert!(backend.reply(PageId::new(1), 7, &too_long).is_err());
    backend.send_message(PageId::new(1), b"{}").unwrap();
    let said = was_heard.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(said, ToHelper::Send { page: 1 });
}

#[test]
fn a_helper_that_cannot_be_written_to_is_ended() {
    let (mut backend, _) = started(|mut fake, _| {
        fake.start();
        // Nothing reads any more, and it still talks: only the writer can notice.
        let Fake {
            from_game,
            to_game,
            killed,
        } = fake;
        drop(from_game);
        let _ = killed.recv_timeout(Duration::from_secs(10));
        drop(to_game);
    });
    let mut events = Vec::new();
    wait_until(|| {
        let _ = backend.send_message(PageId::new(1), b"{}");
        backend.drain_events(&mut events).unwrap();
        !events.is_empty()
    });
    assert_eq!(events, [CRASHED]);
}

/// Looks every millisecond until `done`.
fn wait_until(mut done: impl FnMut() -> bool) {
    for _ in 0..5_000 {
        if done() {
            return;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    panic!("it did not happen");
}

#[test]
fn a_helper_without_an_enforced_sandbox_gives_no_pages() {
    let (mut backend, clock) = backend(|mut fake, launched| {
        assert_eq!(launched, 0, "started again");
        fake.hear();
        fake.say(FromHelper::Hello { protocol: PROTOCOL });
        fake.say(FromHelper::Failed {
            page: 0,
            detail: NO_SANDBOX.to_owned(),
        });
        fake.wait_to_be_killed();
    });
    backend.start(&UiConfig::default(), None).unwrap();
    let refused = UiEvent::PageFailed {
        page: PageId::HOST,
        reason: PageFailure::SandboxNotEnforced,
    };
    assert_eq!(next(&mut backend), [refused]);
    clock.advance(60_000_000);
    let mut events = Vec::new();
    backend.drain_events(&mut events).unwrap();
    assert_eq!(events, []);
}

#[test]
fn a_helper_that_dies_is_a_crash() {
    let (mut backend, _) = backend(|mut fake, _| fake.start());
    backend.start(&UiConfig::default(), None).unwrap();
    assert_eq!(collect(&mut backend, 2), [LOADED, CRASHED]);
    // Calls on what is gone are no error: the service has not heard of it yet.
    backend.create_page(PageId::new(1), &descriptor()).unwrap();
    backend.send_message(PageId::new(1), b"{}").unwrap();
}

#[test]
fn a_helper_that_dies_before_its_host_page_never_started() {
    let (mut backend, _) = backend(|mut fake, _| {
        fake.hear();
    });
    backend.start(&UiConfig::default(), None).unwrap();
    assert!(failed_to_start(&next(&mut backend)));
}

#[test]
fn a_helper_of_another_version_is_not_used() {
    let wrong = Arc::new(Mutex::new(Vec::new()));
    let (mut backend, _) = backend_of(Launcher {
        script: Arc::new(|mut fake, _| {
            fake.hear();
            fake.say(FromHelper::Hello {
                protocol: PROTOCOL + 1,
            });
            fake.say(FromHelper::Loaded { page: 0 });
            fake.wait_to_be_killed();
        }),
        launched: AtomicUsize::new(0),
        open: Handles::default(),
        wrong: wrong.clone(),
    });
    backend.start(&UiConfig::default(), None).unwrap();
    assert!(failed_to_start(&next(&mut backend)));
    // The launcher is told, for the bundle to be repaired.
    assert_eq!(*wrong.lock().unwrap(), [PROTOCOL + 1]);
}

#[test]
fn nonsense_ends_the_helper() {
    let nonsense: [&[u8]; 5] = [
        // A header of four gigabytes.
        &[0xff; 8],
        b"\x02\0\0\0\0\0\0\0{}",
        b"\x07\0\0\0\0\0\0\0\"Quit!\"",
        // A body with what takes none.
        b"\x07\0\0\0\x01\0\0\0\"Alive\"x",
        // Well formed, and nothing a helper may say twice.
        b"\x18\0\0\0\0\0\0\0{\"Hello\":{\"protocol\":1}}",
    ];
    for bytes in nonsense {
        // It stays open: only what it said can end it.
        let (mut backend, _) = backend(move |mut fake, _| {
            fake.start();
            fake.to_game.write_all(bytes).unwrap();
            fake.wait_to_be_killed();
        });
        backend.start(&UiConfig::default(), None).unwrap();
        assert_eq!(collect(&mut backend, 2), [LOADED, CRASHED], "{bytes:?}");
    }
}

#[test]
fn a_helper_that_says_nothing_is_ended_after_five_seconds() {
    let (ended, was_ended) = mpsc::channel();
    let ended = std::sync::Mutex::new(ended);
    let (mut backend, clock) = started(move |mut fake, _| {
        fake.start();
        while !matches!(
            fake.killed.recv_timeout(Duration::from_secs(10)),
            Err(mpsc::RecvTimeoutError::Disconnected)
        ) {}
        ended.lock().unwrap().send(()).unwrap();
    });
    let mut events = Vec::new();
    clock.advance(4_900_000);
    backend.drain_events(&mut events).unwrap();
    assert_eq!(events, []);
    clock.advance(200_000);
    assert_eq!(next(&mut backend), [CRASHED]);
    was_ended.recv_timeout(Duration::from_secs(5)).unwrap();
}

#[test]
fn a_helper_that_does_not_start_is_ended_after_ten_seconds() {
    let (mut backend, clock) = backend(|mut fake, _| {
        fake.hear();
        fake.say(FromHelper::Hello { protocol: PROTOCOL });
        fake.wait_to_be_killed();
    });
    backend.start(&UiConfig::default(), None).unwrap();
    clock.advance(10_000_000);
    assert_eq!(next(&mut backend), [load_error("it did not start in time")]);
}

#[test]
fn without_the_adapter_of_the_game_the_reason_says_so() {
    let launcher = Arc::new(Launcher {
        script: Arc::new(|_, _| {}),
        launched: AtomicUsize::new(0),
        open: Handles::default(),
        wrong: Arc::default(),
    });
    let clock = Arc::new(VirtualClock::new(0, 0));
    let shared: Arc<dyn Clock> = clock.clone();
    let mut backend = CefBackend::new(launcher.clone(), Arc::new(Package), || None, shared);
    backend.start(&UiConfig::default(), None).unwrap();
    clock.advance(10_000_000);
    let unknown = load_error("the game's graphics adapter is unknown");
    assert_eq!(next(&mut backend), [unknown]);
    assert_eq!(launcher.launched.load(Ordering::SeqCst), 0);
}

#[test]
fn a_helper_that_does_not_listen_never_stops_the_game() {
    let (mut backend, _) = started(|mut fake, _| {
        fake.start();
        fake.wait_to_be_killed();
    });
    let message = vec![b' '; 64 * 1024];
    // Far more than the queue and the pipe hold. A call that waited would never come back.
    for _ in 0..1_000 {
        backend.send_message(PageId::new(1), &message).unwrap();
    }
    assert_eq!(next(&mut backend), [CRASHED]);
}

#[test]
fn a_large_file_leaves_room_for_what_the_game_says() {
    let (asked, was_asked) = mpsc::channel();
    let asked = std::sync::Mutex::new(asked);
    let (mut backend, _) = started(move |mut fake, _| {
        fake.start();
        fake.hear();
        fake.say(FromHelper::File {
            request: 1,
            page: 1,
            path: "huge.bin".to_owned(),
        });
        // The first piece is here, so the others are on their way. Nothing more is read.
        fake.hear();
        asked.lock().unwrap().send(()).unwrap();
        fake.wait_to_be_killed();
    });
    backend.create_page(PageId::new(1), &descriptor()).unwrap();
    was_asked.recv_timeout(Duration::from_secs(5)).unwrap();
    // As long as the reader takes to queue 64 pieces, if nothing stops it.
    std::thread::sleep(Duration::from_millis(500));
    // With the 64 pieces of the file in it, the queue of 256 would not take these.
    for _ in 0..230 {
        backend.send_message(PageId::new(1), b"{}").unwrap();
    }
    let mut events = Vec::new();
    backend.drain_events(&mut events).unwrap();
    assert_eq!(events, []);
}

#[test]
fn the_scripts_hear_of_it_what_ui_md_names() {
    let (backend, clock) = backend(|mut fake, _| {
        fake.start();
        // The page is created, and then the helper dies.
        let (create, _) = fake.hear();
        assert!(matches!(create, ToHelper::Create { .. }), "{create:?}");
    });
    let area = CssRect::new(0.0, 0.0, 1920.0, 1080.0);
    let mut ui = UiService::new(Box::new(backend), UiConfig::default(), None, area);
    let page = ui
        .resource_started(descriptor(), clock.monotonic_us())
        .unwrap();
    ui.set_visible(page, true, clock.monotonic_us());
    let mut notices = Vec::new();
    for _ in 0..5_000 {
        ui.tick(clock.monotonic_us(), &mut notices);
        if ui.state() == UiState::Failed {
            break;
        }
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(
        notices,
        [
            UiNotice::Crashed(page),
            UiNotice::Unavailable(page, UiState::Failed)
        ]
    );
}
