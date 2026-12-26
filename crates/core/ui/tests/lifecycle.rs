//! When the browser runs and which pages it holds, over a backend that only takes notes (ui.md §8).

use std::sync::{Arc, Mutex};

use sixm_telemetry::MonotonicUs;
use sixm_ui::{
    AlphaMode, CallbackError, CallbackName, CefInstallInfo, CompositeFrame, CssRect, CssSize,
    Error, MockBackend, PageDescriptor, PageFailure, PageId, Paint, PaintCounts, Payload,
    PixelRect, PixelSize, RecordedCall, Result, Screen, TextureToken, UiBackend, UiConfig, UiEvent,
    UiInput, UiNotice, UiService, UiState,
};

/// A mock that the test keeps a hand on.
#[derive(Clone, Default)]
struct Shared {
    mock: Arc<Mutex<MockBackend>>,
    is_missing: bool,
}

macro_rules! forward {
    ($($name:ident($($arg:ident: $ty:ty),*) -> $out:ty;)*) => {
        $(fn $name(&mut self, $($arg: $ty),*) -> $out {
            self.mock.lock().expect("the mock").$name($($arg),*)
        })*
    };
}

impl UiBackend for Shared {
    fn start(&mut self, cfg: &UiConfig, install: Option<&CefInstallInfo>) -> Result<()> {
        if self.is_missing {
            return Err(Error::Backend("CEF is not installed".to_owned()));
        }
        self.mock.lock().expect("the mock").start(cfg, install)
    }

    forward! {
        create_page(page: PageId, descriptor: &PageDescriptor) -> Result<()>;
        destroy_page(page: PageId) -> Result<()>;
        set_visible(page: PageId, visible: bool, rect: CssRect, z: u8) -> Result<()>;
        send_input(page: PageId, input: UiInput) -> Result<()>;
        send_message(page: PageId, payload: &[u8]) -> Result<u32>;
        reply(page: PageId, seq: u32, body: &[u8]) -> Result<()>;
        set_frame_rate(fps: u32) -> Result<()>;
        resize(viewport: CssSize, scale: f32) -> Result<()>;
        drain_events(out: &mut Vec<UiEvent>) -> Result<usize>;
        drain() -> Result<()>;
        shutdown() -> Result<()>;
        release_texture(token: TextureToken) -> Result<()>;
    }
}

/// What the backend was told, without the details no test here is about.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Did {
    Start,
    Create(PageId),
    Show(PageId),
    Hide(PageId),
    Destroy(PageId),
    Send(PageId),
    Reply(PageId, String),
    Drain,
    Shutdown,
}

fn seen(call: &RecordedCall) -> Option<Did> {
    Some(match call {
        RecordedCall::Start { .. } => Did::Start,
        RecordedCall::CreatePage { page, .. } => Did::Create(*page),
        RecordedCall::SetVisible { page, visible, .. } if *visible => Did::Show(*page),
        RecordedCall::SetVisible { page, .. } => Did::Hide(*page),
        RecordedCall::DestroyPage { page } => Did::Destroy(*page),
        RecordedCall::SendMessage { page, .. } => Did::Send(*page),
        RecordedCall::Reply { page, body, .. } => {
            Did::Reply(*page, String::from_utf8_lossy(body).into_owned())
        }
        RecordedCall::Drain => Did::Drain,
        RecordedCall::Shutdown => Did::Shutdown,
        _ => return None,
    })
}

struct Ui {
    service: UiService,
    backend: Shared,
    now: MonotonicUs,
}

impl Ui {
    fn new() -> Self {
        Self::with(Shared::default(), UiConfig::default())
    }

    fn with(backend: Shared, config: UiConfig) -> Self {
        let area = CssRect::new(0.0, 0.0, 1920.0, 1080.0);
        Self {
            service: UiService::new(Box::new(backend.clone()), config, None, area),
            backend,
            now: MonotonicUs(5_000_000),
        }
    }

    /// One whose host page never loads.
    fn stuck() -> Self {
        let ui = Self::new();
        ui.backend.mock.lock().expect("the mock").set_stuck(true);
        ui
    }

    fn begin(&mut self, resource: &str) -> PageId {
        let close = CallbackName::new("close").expect("a name");
        let page = PageDescriptor::new(resource, "index.html", vec![], vec![close], false);
        let page = page.expect("a page");
        self.service.resource_started(page, self.now).expect("room")
    }

    fn show(&mut self, page: PageId) {
        self.service.set_visible(page, true, self.now);
    }

    fn hide(&mut self, page: PageId) {
        self.service.set_visible(page, false, self.now);
    }

    fn send(&mut self, page: PageId) -> std::result::Result<(), CallbackError> {
        self.service.send_message(page, b"{}", self.now)
    }

    /// Lets time go by, and one frame at its end.
    fn wait(&mut self, ms: i64) -> Vec<UiNotice> {
        self.now.0 += ms * 1_000;
        let mut notices = Vec::new();
        self.service.tick(self.now, &mut notices);
        notices
    }

    fn raise(&mut self, event: UiEvent) -> Vec<UiNotice> {
        let mut mock = self.backend.mock.lock().expect("the mock");
        mock.push_event(event);
        drop(mock);
        self.wait(1)
    }

    fn did(&mut self) -> Vec<Did> {
        let mut mock = self.backend.mock.lock().expect("the mock");
        let did = mock.calls().iter().filter_map(seen).collect();
        mock.clear_calls();
        did
    }

    fn is(&self, state: UiState) -> bool {
        self.service.state() == state
    }
}

/// A resource whose page is shown and loaded.
fn with_a_page() -> (Ui, PageId) {
    let mut ui = Ui::new();
    let page = ui.begin("hud");
    ui.show(page);
    assert!(ui.is(UiState::Starting));
    assert_eq!(ui.wait(1), []);
    assert!(ui.is(UiState::Running));
    assert_eq!(ui.did(), [Did::Start, Did::Create(page), Did::Show(page)]);
    (ui, page)
}

#[test]
fn without_a_page_nothing_is_loaded() {
    let mut ui = Ui::new();
    for _ in 0..100 {
        assert_eq!(ui.wait(1_000), []);
    }
    ui.service.disconnected();
    ui.service.shutdown().expect("nothing to end");
    assert!(ui.is(UiState::Dormant));
    assert_eq!(ui.did(), []);
}

#[test]
fn a_page_is_loaded_when_it_is_shown_and_not_before() {
    let mut ui = Ui::new();
    let page = ui.begin("hud");
    assert_eq!(ui.did(), [Did::Start]);
    ui.hide(page);
    ui.wait(1);
    assert!(ui.is(UiState::Running));
    assert_eq!(ui.did(), []);
    assert_eq!(ui.send(page), Err(CallbackError::ResourceStopped));

    ui.show(page);
    assert_eq!(ui.send(page), Ok(()));
    ui.hide(page);
    ui.show(page);
    let (show, send) = (Did::Show(page), Did::Send(page));
    let expected = [Did::Create(page), show.clone(), send, Did::Hide(page), show];
    assert_eq!(ui.did(), expected);
}

/// A script shows its page and talks to it in its first line, long before the browser is up.
#[test]
fn what_a_script_says_early_reaches_its_page() {
    let mut ui = Ui::stuck();
    let page = ui.begin("hud");
    ui.show(page);
    for _ in 0..3 {
        ui.send(page).expect("it waits");
    }
    ui.wait(1_000);
    assert_eq!(ui.did(), [Did::Start]);
    ui.raise(UiEvent::PageLoaded { page: PageId::HOST });
    let send = Did::Send(page);
    let expected = [
        Did::Create(page),
        Did::Show(page),
        send.clone(),
        send.clone(),
        send,
    ];
    assert_eq!(ui.did(), expected);

    // Not without end.
    let mut ui = Ui::stuck();
    let page = ui.begin("hud");
    ui.show(page);
    let mut sent = Vec::new();
    for _ in 0..80 {
        ui.wait(100);
        sent.push(ui.send(page));
    }
    assert_eq!(sent.iter().filter(|it| it.is_ok()).count(), 64);
    assert_eq!(sent[64], Err(CallbackError::RateLimited));
}

#[test]
fn a_browser_that_does_not_load_in_ten_seconds_has_failed() {
    let mut ui = Ui::stuck();
    let page = ui.begin("hud");
    ui.show(page);
    assert_eq!(ui.wait(9_999), []);
    assert!(ui.is(UiState::Starting));
    let failed = |page| UiNotice::Unavailable(page, UiState::Failed);
    assert_eq!(ui.wait(1), [failed(page)]);
    assert!(ui.is(UiState::Failed));
    ui.did();

    // The rest of the session goes on without: nothing is an error, and nothing is tried again.
    assert_eq!(ui.send(page), Ok(()));
    let late = ui.begin("menu");
    ui.show(late);
    assert_eq!(ui.send(late), Ok(()));
    assert_eq!(ui.wait(1), [failed(late)]);
    assert_eq!(ui.raise(UiEvent::PageLoaded { page: PageId::HOST }), []);
    ui.service.disconnected();
    ui.begin("hud");
    ui.wait(60_000);
    assert!(ui.is(UiState::Failed));
    assert_eq!(ui.did(), []);
}

#[test]
fn a_browser_that_cannot_start_has_failed() {
    let missing = Shared {
        is_missing: true,
        ..Shared::default()
    };
    let disabled = UiConfig {
        enabled: false,
        ..UiConfig::default()
    };
    for (backend, config) in [
        (missing, UiConfig::default()),
        (Shared::default(), disabled),
    ] {
        let mut ui = Ui::with(backend, config);
        let page = ui.begin("hud");
        assert!(ui.is(UiState::Failed));
        let notices = ui.wait(1);
        assert_eq!(notices, [UiNotice::Unavailable(page, UiState::Failed)]);
        assert_eq!(ui.did(), []);
    }

    let mut ui = Ui::stuck();
    ui.begin("hud");
    let reason = PageFailure::LoadError("the helper ended".to_owned());
    let page = PageId::HOST;
    assert_eq!(ui.raise(UiEvent::PageFailed { page, reason }).len(), 1);
    assert!(ui.is(UiState::Failed));
}

/// The exit test of D1 leaves a server and comes back, and a process can load the library only once.
#[test]
fn leaving_and_coming_back_does_not_end_the_browser() {
    let (mut ui, page) = with_a_page();
    ui.service.disconnected();
    assert!(ui.is(UiState::Draining));
    assert_eq!(ui.did(), [Did::Destroy(page), Did::Drain]);
    assert_eq!(ui.wait(600_000), []);

    let again = ui.begin("hud");
    assert_ne!(again, page);
    ui.show(again);
    ui.wait(1);
    assert!(ui.is(UiState::Running));
    let expected = [Did::Start, Did::Create(again), Did::Show(again)];
    assert_eq!(ui.did(), expected);

    // Left while it still starts: released as soon as it has.
    let mut ui = Ui::stuck();
    ui.begin("hud");
    ui.service.disconnected();
    assert!(ui.is(UiState::Starting));
    ui.raise(UiEvent::PageLoaded { page: PageId::HOST });
    assert!(ui.is(UiState::Draining));
    assert_eq!(ui.did(), [Did::Start, Did::Drain]);

    ui.service.shutdown().expect("the end");
    assert_eq!(ui.did(), [Did::Shutdown]);
}

#[test]
fn the_page_shown_least_recently_makes_room() {
    let mut ui = Ui::new();
    let pages = ["a", "b", "c", "d", "e"].map(|resource| ui.begin(resource));
    for page in pages {
        ui.show(page);
    }
    ui.wait(1);
    let loaded =
        |ui: &Ui| pages.map(|page| ui.service.page(page).expect("it runs").is_materialized());
    assert_eq!(loaded(&ui), [false, true, true, true, true]);
    ui.did();

    // Shown again, `b` is newer than `c`.
    ui.show(pages[1]);
    ui.did();
    ui.show(pages[0]);
    let expected = [
        Did::Destroy(pages[2]),
        Did::Create(pages[0]),
        Did::Show(pages[0]),
    ];
    assert_eq!(ui.did(), expected);

    // A hidden one goes before all that are shown, and the one hidden first before the others.
    ui.hide(pages[4]);
    ui.wait(1);
    ui.hide(pages[0]);
    ui.did();
    ui.show(pages[2]);
    assert_eq!(ui.did()[0], Did::Destroy(pages[4]));
}

#[test]
fn a_hidden_page_is_unloaded_after_thirty_seconds() {
    let (mut ui, page) = with_a_page();
    assert_eq!(ui.wait(3_600_000), [], "a page that is shown stays");
    ui.hide(page);
    ui.wait(20_000);
    // Hidden twice is hidden since the first time.
    ui.hide(page);
    ui.wait(9_000);
    assert_eq!(ui.did(), [Did::Hide(page), Did::Hide(page)]);
    ui.wait(1_000);
    assert_eq!(ui.did(), [Did::Destroy(page)]);
    assert_eq!(ui.send(page), Err(CallbackError::ResourceStopped));
    ui.show(page);
    assert_eq!(ui.did(), [Did::Create(page), Did::Show(page)]);
}

#[test]
fn the_browser_drains_thirty_seconds_after_the_last_page() {
    let (mut ui, page) = with_a_page();
    ui.hide(page);
    ui.wait(30_000);
    assert!(ui.is(UiState::Running));
    ui.did();
    assert_eq!(ui.wait(29_000), []);
    assert!(ui.is(UiState::Running));
    let drained = UiNotice::Unavailable(page, UiState::Draining);
    assert_eq!(ui.wait(1_000), [drained]);
    assert!(ui.is(UiState::Draining));
    assert_eq!(ui.did(), [Did::Drain]);

    // The same resource still runs, and shows its page again.
    ui.show(page);
    assert!(ui.is(UiState::Starting));
    ui.wait(1);
    let expected = [Did::Start, Did::Create(page), Did::Show(page)];
    assert_eq!(ui.did(), expected);
}

#[test]
fn a_page_that_crashes_twice_in_a_minute_is_gone() {
    let (mut ui, page) = with_a_page();
    let other = ui.begin("menu");
    ui.show(other);
    ui.did();
    let crash = UiEvent::Crashed { page };
    assert_eq!(ui.raise(crash.clone()), [UiNotice::Crashed(page)]);
    let again = [Did::Destroy(page), Did::Create(page), Did::Show(page)];
    assert_eq!(ui.did(), again);

    // After the window it is as if it never had.
    ui.wait(60_000);
    assert_eq!(ui.raise(crash.clone()), [UiNotice::Crashed(page)]);
    ui.did();
    ui.wait(59_000);
    let failed = UiNotice::Failed(page, PageFailure::Crashed);
    assert_eq!(ui.raise(crash.clone()), [failed]);
    assert_eq!(ui.did(), [Did::Destroy(page)]);
    assert_eq!(ui.raise(crash), []);

    ui.show(page);
    assert_eq!(ui.send(page), Ok(()), "a script need not know");
    assert_eq!(ui.send(other), Ok(()));
    assert_eq!(ui.did(), [Did::Send(other)]);
    assert!(ui.is(UiState::Running));

    // Until its resource restarts.
    let restarted = ui.begin("hud");
    ui.show(restarted);
    assert_eq!(ui.did(), [Did::Create(restarted), Did::Show(restarted)]);
}

#[test]
fn a_page_that_does_not_load_is_gone_and_the_others_stay() {
    let (mut ui, page) = with_a_page();
    let reason = PageFailure::NotFound;
    let event = UiEvent::PageFailed {
        page,
        reason: reason.clone(),
    };
    assert_eq!(ui.raise(event), [UiNotice::Failed(page, reason)]);
    assert!(ui.is(UiState::Running));
    assert_eq!(ui.did(), [Did::Destroy(page)]);
}

#[test]
fn the_host_page_is_loaded_again_once() {
    let (mut ui, page) = with_a_page();
    let hidden = ui.begin("menu");
    ui.did();
    let crash = UiEvent::Crashed { page: PageId::HOST };
    assert_eq!(ui.raise(crash.clone()), [UiNotice::Crashed(page)]);
    ui.wait(1);
    assert!(ui.is(UiState::Running));
    let expected = [Did::Start, Did::Create(page), Did::Show(page)];
    assert_eq!(ui.did(), expected);

    let failed = [page, hidden].map(|page| UiNotice::Unavailable(page, UiState::Failed));
    assert_eq!(ui.raise(crash), failed);
    assert!(ui.is(UiState::Failed));
}

#[test]
fn a_restart_begins_from_nothing() {
    let (mut ui, page) = with_a_page();
    let ask = |ui: &mut Ui| {
        let asked = ui.service.request("hud.sixm", "close", b"{}", ui.now);
        match asked {
            Ok(UiEvent::Callback { seq, .. }) => seq,
            other => panic!("{other:?}"),
        }
    };
    ui.send(page).expect("loaded");
    let open = ask(&mut ui);
    assert_eq!(open, 2);
    ui.did();

    let again = ui.begin("hud");
    let did = ui.did();
    let Did::Reply(to, body) = &did[0] else {
        panic!("{did:?}");
    };
    assert!(*to == page && body.contains("resource_stopped"), "{body}");
    assert_eq!(did[1..], [Did::Destroy(page)]);
    assert!(ui.service.page(page).is_none());
    assert_eq!(ask(&mut ui), 1, "the numbers begin again");

    // Its answer goes to the page that asked.
    ui.service.complete_callback(again, 1, Ok(b"true"));
    assert!(matches!(&ui.did()[..], [Did::Reply(to, _)] if *to == again));
}

fn paint(token: u64, number: u32) -> Paint {
    Paint {
        texture: TextureToken::from_u64(token).expect("not zero"),
        handle: 0x40,
        number,
    }
}

impl Ui {
    fn frame(&self) -> CompositeFrame {
        let mut frame = CompositeFrame::default();
        assert!(self.service.frame_source().take_latest(&mut frame));
        frame
    }

    /// The pages in the frame, from the bottom, with the number of each picture.
    fn drawn(&self) -> Vec<(PageId, u32)> {
        let frame = self.frame();
        frame
            .visible_quads()
            .map(|quad| (quad.page, quad.paint.number))
            .collect()
    }

    fn painted(&mut self, page: PageId, number: u32) {
        let paint = paint(u64::from(page.get()), number);
        self.raise(UiEvent::Painted { page, paint });
    }
}

#[test]
fn a_frame_has_the_newest_picture_of_each_page_that_is_seen_the_last_shown_on_top() {
    let (mut ui, first) = with_a_page();
    let source = ui.service.frame_source();
    assert!(!source.has_content(), "a page without a picture");

    let mut mock = ui.backend.mock.lock().expect("the mock");
    for number in 1..=3 {
        let paint = paint(9, number);
        mock.push_event(UiEvent::Painted { page: first, paint });
    }
    drop(mock);
    ui.wait(1);
    assert!(source.has_content());
    assert_eq!(ui.drawn(), [(first, 3)]);
    let quad = ui.frame().quads[0].expect("a quad");
    assert_eq!(quad.dst, PixelRect::new(0, 0, 1920, 1080));
    assert_eq!(quad.alpha, AlphaMode::Premultiplied);

    let second = ui.begin("map");
    ui.show(second);
    ui.painted(second, 1);
    assert_eq!(ui.drawn(), [(first, 3), (second, 1)]);
    ui.hide(first);
    ui.wait(1);
    assert_eq!(ui.drawn(), [(second, 1)]);
    // Its picture is kept for when it is seen again, and it is on top then.
    ui.show(first);
    ui.wait(1);
    assert_eq!(ui.drawn(), [(second, 1), (first, 3)]);

    ui.service.resource_stopped(second);
    ui.wait(1);
    assert_eq!(ui.drawn(), [(first, 3)]);
    ui.service.disconnected();
    assert!(!source.has_content());
}

#[test]
fn every_picture_of_the_browser_is_counted_and_every_one_it_could_not_share() {
    let (mut ui, page) = with_a_page();
    assert_eq!(ui.service.paint_counts(), PaintCounts::default());
    for number in 1..=3 {
        let paint = paint(u64::from(number), number);
        ui.raise(UiEvent::Painted { page, paint });
    }
    // Also one of a page that is not there: the browser did paint it.
    let gone = PageId::new(99);
    let paint = paint(9, 9);
    ui.raise(UiEvent::Painted { page: gone, paint });
    ui.raise(UiEvent::CpuPaintDropped { page });
    let expected = PaintCounts {
        paints: 4,
        dropped: 1,
    };
    assert_eq!(ui.service.paint_counts(), expected);
}

/// The textures that the backend got back, by their tokens.
fn released(ui: &Ui) -> Vec<u64> {
    let mock = ui.backend.mock.lock().expect("the mock");
    let calls = mock.calls().iter();
    calls
        .filter_map(|call| match call {
            RecordedCall::ReleaseTexture { token } => Some(token.get()),
            _ => None,
        })
        .collect()
}

#[test]
fn a_replaced_texture_goes_back_once_the_gpu_no_longer_reads_it() {
    let (mut ui, page) = with_a_page();
    let source = ui.service.frame_source();
    let show = |ui: &mut Ui, token| {
        let paint = paint(token, 1);
        ui.raise(UiEvent::Painted { page, paint });
    };
    ui.did();
    show(&mut ui, 1);
    let with_one = ui.frame().epoch;
    show(&mut ui, 2);
    let with_two = ui.frame().epoch;
    source.drawn(with_one);
    ui.wait(1);
    assert_eq!(released(&ui), [0_u64; 0], "the GPU may still read 1");
    source.drawn(with_two);
    ui.wait(1);
    assert_eq!(released(&ui), [1]);

    // Of two paints in one frame the first was never drawn.
    ui.did();
    let mut mock = ui.backend.mock.lock().expect("the mock");
    for token in [3, 4] {
        let paint = paint(token, 1);
        mock.push_event(UiEvent::Painted { page, paint });
    }
    drop(mock);
    ui.wait(1);
    assert_eq!(released(&ui), [3]);
    source.drawn(ui.frame().epoch);
    ui.wait(1);
    assert_eq!(released(&ui), [3, 2]);

    // What is for no page is not kept at all.
    ui.did();
    ui.raise(UiEvent::Painted {
        page: PageId::new(999),
        paint: paint(5, 1),
    });
    assert_eq!(released(&ui), [5]);
}

#[test]
fn a_picture_does_not_outlive_the_page_that_painted_it() {
    let (mut ui, page) = with_a_page();
    ui.painted(page, 1);
    // Loaded again after a crash, it has painted nothing yet.
    ui.raise(UiEvent::Crashed { page });
    assert_eq!(ui.drawn(), []);
    ui.painted(page, 2);
    ui.raise(UiEvent::Crashed { page: PageId::HOST });
    assert_eq!(ui.drawn(), []);
    // The frame says that pictures of it may still be open.
    assert!(!ui.service.frame_source().has_content());
    assert_eq!(ui.frame().unloads, 2);
}

#[test]
fn a_picture_without_a_handle_or_of_no_page_is_not_drawn() {
    let (mut ui, page) = with_a_page();
    let mut paint = paint(1, 1);
    paint.handle = 0;
    ui.raise(UiEvent::Painted { page, paint });
    paint.handle = 0x40;
    ui.raise(UiEvent::Painted {
        page: PageId::new(999),
        paint,
    });
    assert!(!ui.service.frame_source().has_content());
}

#[test]
fn the_pages_follow_a_resize_that_the_present_hook_reports() {
    let (mut ui, page) = with_a_page();
    ui.service.resize(
        CssSize {
            width: 960.0,
            height: 540.0,
        },
        2.0,
    );
    // Each page gets its new place.
    assert_eq!(ui.did(), [Did::Show(page)]);
    ui.painted(page, 1);
    assert_eq!(ui.frame().viewport, PixelSize::new(1920, 1080));
    ui.service.frame_source().resized(PixelSize::new(1280, 720));
    ui.wait(1);
    let frame = ui.frame();
    assert_eq!(frame.viewport, PixelSize::new(1280, 720));
    let quad = frame.quads[0].expect("a quad");
    assert_eq!(quad.dst, PixelRect::new(0, 0, 1280, 720));
}

fn view(token: u64) -> UiEvent {
    UiEvent::Painted {
        page: PageId::HOST,
        paint: paint(token, u32::try_from(token).expect("small")),
    }
}

/// One browser draws all pages into one picture, and each frame has it once while a page is seen.
#[test]
fn the_picture_of_the_view_is_one_quad_while_any_page_is_seen() {
    let (mut ui, first) = with_a_page();
    let second = ui.begin("map");
    ui.show(second);
    ui.wait(1);
    ui.raise(view(1));
    assert_eq!(ui.drawn(), [(PageId::HOST, 1)]);
    // A page gets input once it has loaded.
    ui.raise(UiEvent::PageLoaded { page: second });
    ui.service.set_focus(second, true, false, ui.now);
    ui.did();
    ui.hide(first);
    ui.wait(1);
    assert_eq!(ui.drawn(), [(PageId::HOST, 1)], "the other one is seen");
    // Input is for the page that has the focus, not for the view.
    ui.service.input(UiInput::Key {
        code: 0x41,
        down: true,
    });
    let mock = ui.backend.mock.lock().expect("the mock");
    let mut calls = mock.calls().iter();
    assert!(calls.any(|it| matches!(it, RecordedCall::Input { page, .. } if *page == second)));
}

/// What was there before must not flash up when a page is shown again.
#[test]
fn no_old_picture_of_the_view_is_drawn() {
    type Change = fn(&mut Ui, PageId);
    let changes: [(&str, Change); 4] = [
        ("hidden", |ui, page| {
            ui.hide(page);
            ui.wait(1);
            // Painted while nothing is seen: not kept.
            ui.raise(view(2));
            assert_eq!(released(ui), [2]);
            ui.show(page);
        }),
        ("resized", |ui, _| {
            let size = CssSize {
                width: 800.0,
                height: 600.0,
            };
            ui.service.resize(size, 1.0);
        }),
        ("the helper gone", |ui, _| {
            ui.raise(UiEvent::Crashed { page: PageId::HOST });
            ui.wait(1);
        }),
        ("disconnected", |ui, _| {
            ui.service.disconnected();
            let page = ui.begin("hud");
            ui.show(page);
            ui.wait(1);
            ui.wait(1);
        }),
    ];
    for (name, change) in changes {
        let (mut ui, page) = with_a_page();
        ui.raise(view(1));
        ui.did();
        change(&mut ui, page);
        ui.wait(1);
        assert_eq!(ui.drawn(), [], "{name}");
        ui.raise(view(3));
        assert_eq!(ui.drawn(), [(PageId::HOST, 3)], "{name}");
    }
}

#[test]
fn a_texture_of_the_view_goes_back_once_no_frame_has_it() {
    type Change = fn(&mut Ui, PageId);
    let changes: [(&str, Change); 3] = [
        ("replaced", |ui, _| {
            ui.raise(view(2));
        }),
        ("hidden", |ui, page| {
            ui.hide(page);
        }),
        // The backend holds a handle of it, so it hears of it too.
        ("the helper gone", |ui, _| {
            ui.raise(UiEvent::Crashed { page: PageId::HOST });
        }),
    ];
    for (name, change) in changes {
        let (mut ui, page) = with_a_page();
        let source = ui.service.frame_source();
        ui.raise(view(1));
        let with_it = ui.frame().epoch;
        ui.did();
        change(&mut ui, page);
        ui.wait(1);
        source.drawn(with_it);
        ui.wait(1);
        assert_eq!(
            released(&ui),
            [0_u64; 0],
            "{name}: the GPU may still read it"
        );
        source.drawn(ui.frame().epoch);
        ui.wait(1);
        assert_eq!(released(&ui), [1], "{name}");
    }
}

#[test]
fn a_present_hook_that_draws_nothing_gets_every_texture_back() {
    let (mut ui, _) = with_a_page();
    ui.did();
    for token in 1..=100 {
        ui.raise(view(token));
    }
    // All but the one that is drawn and those that wait for a draw.
    assert_eq!(released(&ui), (1..=35).collect::<Vec<_>>());
}

/// A question as the backend raises it, under its own number.
fn question(page: PageId, number: u32, name: &str) -> UiEvent {
    UiEvent::Callback {
        page,
        seq: number,
        name: CallbackName::new(name).expect("a name"),
        payload: Payload::from("{}"),
    }
}

/// The number of the bridge of the one question the script hears of.
fn asked(notices: &[UiNotice]) -> u32 {
    match notices {
        [UiNotice::Asked(UiEvent::Callback { seq, .. })] => *seq,
        other => panic!("{other:?}"),
    }
}

/// The replies the backend was given, with the numbers they went under.
fn replies(ui: &Ui) -> Vec<(u32, String)> {
    let mut mock = ui.backend.mock.lock().expect("the mock");
    let replies = mock.calls().iter().filter_map(|call| match call {
        RecordedCall::Reply { seq, body, .. } => {
            Some((*seq, String::from_utf8_lossy(body).into_owned()))
        }
        _ => None,
    });
    let replies = replies.collect();
    mock.clear_calls();
    replies
}

#[test]
fn a_question_of_the_backend_is_answered_under_its_number() {
    let (mut ui, page) = with_a_page();
    let seq = asked(&ui.raise(question(page, 70, "close")));
    assert_eq!(replies(&ui), []);
    ui.service.complete_callback(page, seq, Ok(b"true"));
    let body = format!("{{\"v\":1,\"seq\":{seq},\"ok\":true,\"payload\":true}}");
    assert_eq!(replies(&ui), [(70, body)]);

    // A script that takes too long: the reply of the timeout goes the same way.
    asked(&ui.raise(question(page, 71, "close")));
    ui.wait(5_000);
    let [(71, body)] = &replies(&ui)[..] else {
        panic!("no timeout");
    };
    assert!(body.contains("\"busy\""), "{body}");
}

#[test]
fn a_question_beyond_the_limits_never_reaches_the_script() {
    let config = UiConfig {
        max_callback_per_sec: 1,
        ..UiConfig::default()
    };
    let mut ui = Ui::with(Shared::default(), config);
    let page = ui.begin("hud");
    ui.show(page);
    ui.wait(1);
    ui.did();

    asked(&ui.raise(question(page, 1, "close")));
    for (number, name, code) in [
        (2, "close", "rate_limited"),
        (3, "open", "unknown_callback"),
    ] {
        assert_eq!(ui.raise(question(page, number, name)), []);
        let got = replies(&ui);
        let [(to, body)] = &got[..] else {
            panic!("{got:?}");
        };
        assert!(*to == number && body.contains(code), "{to} {body}");
    }
}

#[test]
fn what_a_page_asked_before_it_crashed_is_not_answered() {
    let (mut ui, page) = with_a_page();
    let seq = asked(&ui.raise(question(page, 7, "close")));
    ui.raise(UiEvent::Crashed { page });
    ui.did();
    // The new page may ask under the same number.
    ui.service.complete_callback(page, seq, Ok(b"true"));
    ui.wait(6_000);
    assert_eq!(replies(&ui), []);
}

#[test]
fn without_a_sandbox_there_are_no_pages_and_no_second_try() {
    let mut ui = Ui::stuck();
    let page = ui.begin("hud");
    ui.show(page);
    ui.did();

    let refused = UiEvent::PageFailed {
        page: PageId::HOST,
        reason: PageFailure::SandboxNotEnforced,
    };
    assert_eq!(ui.raise(refused), [UiNotice::NoSandbox(page)]);
    assert!(ui.is(UiState::Failed));
    let late = ui.begin("menu");
    ui.show(late);
    assert_eq!(ui.send(late), Ok(()));
    assert_eq!(ui.wait(60_000), [UiNotice::NoSandbox(late)]);
    assert!(!ui.did().contains(&Did::Start));
}

#[test]
fn the_next_session_draws_where_the_last_one_did() {
    let screen = Screen::new();
    let source = screen.frame_source();
    let mut frame = CompositeFrame::default();
    let (mut first, _) = with_a_page();
    first.service.draw_on(&screen);
    source.resized(PixelSize::new(1280, 720));
    first.wait(1);
    first.raise(view(1));
    assert!(source.take_latest(&mut frame));
    let last = frame.epoch;
    first.service.shutdown().expect("shut down");
    assert!(!source.has_content(), "nothing of the last session is left");

    let mut second = Ui::new();
    second.service.draw_on(&screen);
    let page = second.begin("hud");
    second.show(page);
    second.wait(1);
    second.wait(1);
    // The window has not changed, and the new service knows its size all the same.
    let of_the_window = |it: &RecordedCall| matches!(it, RecordedCall::Resize { viewport, .. } if viewport.width == 1280.0);
    let mock = second.backend.mock.lock().expect("the mock");
    assert!(mock.calls().iter().any(of_the_window));
    drop(mock);
    second.raise(view(2));
    assert!(source.take_latest(&mut frame));
    assert!(frame.epoch > last, "{} after {last}", frame.epoch);
}
